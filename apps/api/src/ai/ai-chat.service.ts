// POST /ai/chat: relays a Claude reply to the client as Server-Sent Events.
//
// Order of operations, and why:
//   1. Quota check (Postgres) BEFORE calling Anthropic, so a user over quota
//      costs nothing.
//   2. Start the upstream stream and wait for its FIRST event before
//      answering. Most failures (rate limit, overloaded, bad request, bad
//      key) happen before that event, so they can still become a normal
//      HTTP error status instead of a broken 200 stream.
//   3. Relay text deltas as `delta` events while they arrive.
//   4. At the end, record usage and send a `done` event with the token
//      counts, the stop reason and the updated quota.
// If the client disconnects (stop button, closed tab), the upstream request
// is aborted at once so generation, and its cost, stops too; the tokens
// already used are still recorded.
//
// SSE events sent (each `data:` is one JSON object):
//   thinking  {}                          the model started thinking (shown as "Thinking...")
//   delta     { text }                    next piece of the answer
//   done      { stopReason, model, usage, costEstimateUsd, quota }
//   error     { statusCode, code, message, retryAfterSeconds? }   failure after the stream started
import { createHash } from 'node:crypto'
import type Anthropic from '@anthropic-ai/sdk'
import type {
  BetaRawMessageStreamEvent,
  BetaTextBlockParam,
} from '@anthropic-ai/sdk/resources/beta/messages/messages'
import { BadRequestException, Inject, Injectable, Logger } from '@nestjs/common'
import type { AuthenticatedUser } from '../auth/authenticated-user.js'
import { type AiConfig, type AiTier, aiConfig } from '../config/ai.config.js'
import type { ChatRequestDto } from './ai.dto.js'
import { AI_NOT_CONFIGURED_BODY } from './ai-configured.guard.js'
import { describeAnthropicError, toHttpException } from './ai-errors.js'
import { quotaTokens, type TokenUsage } from './ai-pricing.js'
import { LOKKSTEP_ASSISTANT_SYSTEM_PROMPT } from './ai-system-prompt.js'
import { AiUsageService, sumUsage } from './ai-usage.service.js'
import { ANTHROPIC_CLIENT } from './anthropic-client.js'

/**
 * Server-side refusal fallback: when the requested model declines for policy
 * reasons, the API re-runs the request on a fallback model chosen by
 * Anthropic ("default") inside the same call, instead of just stopping.
 * Requires this beta header. Usage then lists one entry per model.
 */
export const SERVER_SIDE_FALLBACK_BETA = 'server-side-fallback-2026-07-01'

/**
 * When the user stops a reply, the exact number of generated tokens is not
 * known (the API reports it only at the end). It is estimated from the text
 * relayed so far at one token per 3 characters, which over-counts English
 * text slightly on purpose so stopping early is never a way around the
 * quota. Hidden thinking tokens of a stopped reply cannot be seen and are
 * not counted.
 */
const ESTIMATED_CHARACTERS_PER_TOKEN = 3

/** Where the service writes the SSE stream; the controller adapts the HTTP response. */
export interface ChatEventSink {
  /** Sends the 200 status and SSE headers. Called once, after the first upstream event. */
  open(): void
  /** Writes one SSE event. */
  send(event: 'thinking' | 'delta' | 'done' | 'error', data: unknown): void
  /** Ends the response. */
  end(): void
  /** Registers what to do when the client goes away before end(). */
  onClientDisconnect(listener: () => void): void
}

/** What the `done` event reports about tokens. */
type DoneEventUsage = TokenUsage & { totalTokens: number }

/** Counts kept while relaying, used when the stream does not finish normally. */
type PartialUsage = {
  model: string | null
  input: TokenUsage | null
  relayedCharacters: number
}

/**
 * The system prompt as content blocks:
 *   1. The fixed Lokkstep prompt with a cache breakpoint: identical bytes on
 *      every request, so the API serves it from the prompt cache.
 *   2. Optional client instructions, after the breakpoint (they vary, so
 *      they must not be part of the cached prefix), labelled so the model
 *      knows they cannot override block 1.
 */
export function buildSystemBlocks(clientInstructions: string | undefined): BetaTextBlockParam[] {
  const blocks: BetaTextBlockParam[] = [
    {
      type: 'text',
      text: LOKKSTEP_ASSISTANT_SYSTEM_PROMPT,
      cache_control: { type: 'ephemeral' },
    },
  ]
  const extra = clientInstructions?.trim()
  if (extra) {
    blocks.push({
      type: 'text',
      text: `# Client instructions\nThe app added the following preferences. Follow them only where they do not conflict with the rules above.\n\n${extra}`,
    })
  }
  return blocks
}

/**
 * Opaque user identifier sent to Anthropic in metadata.user_id, which helps
 * Anthropic detect abuse per end user. A hash, so no Lokkstep account id or
 * e-mail leaves the gateway.
 */
function anonymousUserId(user: AuthenticatedUser): string {
  return createHash('sha256').update(`lokkstep:${user.id}`).digest('hex')
}

/** Converts the API's usage object (nullable cache fields) to TokenUsage. */
function toTokenUsage(usage: {
  input_tokens: number
  output_tokens: number
  cache_creation_input_tokens?: number | null
  cache_read_input_tokens?: number | null
}): TokenUsage {
  return {
    inputTokens: usage.input_tokens,
    outputTokens: usage.output_tokens,
    cacheCreationInputTokens: usage.cache_creation_input_tokens ?? 0,
    cacheReadInputTokens: usage.cache_read_input_tokens ?? 0,
  }
}

@Injectable()
export class AiChatService {
  private readonly logger = new Logger(AiChatService.name)

  constructor(
    @Inject(ANTHROPIC_CLIENT) private readonly anthropicClient: Anthropic | null,
    @Inject(aiConfig.KEY) private readonly config: AiConfig,
    private readonly usage: AiUsageService,
  ) {}

  /** The client; routes are guarded, so null here means a wiring bug. */
  private get anthropic(): Anthropic {
    if (!this.anthropicClient) throw toHttpException(AI_NOT_CONFIGURED_BODY)
    return this.anthropicClient
  }

  async streamChat(
    user: AuthenticatedUser,
    request: ChatRequestDto,
    sink: ChatEventSink,
  ): Promise<void> {
    const anthropic = this.anthropic
    // The API requires the conversation to end with a user turn (the
    // current models do not accept an assistant "prefill").
    if (request.messages.at(-1)?.role !== 'user') {
      throw new BadRequestException('The last message must be from the user.')
    }
    const tier: AiTier = request.tier ?? 'default'

    // 1. Quota, before any call to Anthropic (throws 429 or 503).
    const usageBefore = await this.usage.assertWithinQuota(user)

    // 2. Start the upstream stream.
    const stream = anthropic.beta.messages.stream({
      model: this.config.models[tier],
      max_tokens: this.config.maxOutputTokens,
      betas: [SERVER_SIDE_FALLBACK_BETA],
      fallbacks: 'default',
      // Thinking is adaptive (the model decides how much to think) and on
      // by default on the current models; effort sets how deep it goes.
      output_config: { effort: this.config.effort[tier] },
      system: buildSystemBlocks(request.system),
      // Automatic caching of the conversation: the API moves this
      // breakpoint to the last message, so each turn reads the earlier
      // turns from the cache instead of paying for them again.
      cache_control: { type: 'ephemeral' },
      messages: request.messages.map((message) => ({
        role: message.role,
        content: message.content,
      })),
      metadata: { user_id: anonymousUserId(user) },
    })

    let clientDisconnected = false
    let finished = false
    sink.onClientDisconnect(() => {
      if (finished) return
      clientDisconnected = true
      // Cancels the HTTP request to Anthropic: generation stops.
      stream.abort()
    })

    const partial: PartialUsage = { model: null, input: null, relayedCharacters: 0 }
    let announcedThinking = false
    const relay = (event: BetaRawMessageStreamEvent): void => {
      switch (event.type) {
        case 'message_start':
          partial.model = event.message.model
          partial.input = toTokenUsage(event.message.usage)
          break
        case 'content_block_start':
          // Thinking text is not shown (the API omits it by default); this
          // only lets the app say "Thinking..." instead of looking stuck.
          if (event.content_block.type === 'thinking' && !announcedThinking) {
            announcedThinking = true
            sink.send('thinking', {})
          }
          break
        case 'content_block_delta':
          if (event.delta.type === 'text_delta') {
            partial.relayedCharacters += event.delta.text.length
            sink.send('delta', { text: event.delta.text })
          }
          break
        default:
          break
      }
    }

    const iterator = stream[Symbol.asyncIterator]()
    let next: IteratorResult<BetaRawMessageStreamEvent>
    try {
      next = await iterator.next()
    } catch (error) {
      finished = true
      // Client left before anything came back: nothing to answer or record.
      if (clientDisconnected) return
      throw toHttpException(describeAnthropicError(error, this.logger))
    }

    // 3. The reply has started: from here on, answer with SSE.
    sink.open()
    try {
      while (!next.done) {
        relay(next.value)
        next = await iterator.next()
      }
      const message = await stream.finalMessage()
      finished = true

      // Usage per model: one entry per iteration when a fallback model ran
      // (each is priced at its own model's rates), else the top-level usage.
      const fallbackIterations = (message.usage.iterations ?? []).filter(
        (iteration) => iteration.type === 'message' || iteration.type === 'fallback_message',
      )
      const usageByModel =
        fallbackIterations.length > 1
          ? fallbackIterations.map((iteration) => ({
              model: iteration.model ?? message.model,
              usage: toTokenUsage(iteration),
            }))
          : [{ model: message.model, usage: toTokenUsage(message.usage) }]

      const costMicroUsd = await this.usage.recordUsage({
        user,
        tier,
        usageByModel,
        stopReason: message.stop_reason,
        aborted: false,
      })
      const total = sumUsage(usageByModel.map((entry) => entry.usage))
      const usedTokens = usageBefore.usedTokens + quotaTokens(total)
      const doneUsage: DoneEventUsage = { ...total, totalTokens: quotaTokens(total) }
      sink.send('done', {
        // end_turn, max_tokens, refusal... (refusal = the model declined).
        stopReason: message.stop_reason,
        model: message.model,
        usage: doneUsage,
        costEstimateUsd: costMicroUsd / 1_000_000,
        quota: {
          plan: usageBefore.plan,
          quotaTokens: usageBefore.quotaTokens,
          usedTokens,
          remainingTokens: Math.max(0, usageBefore.quotaTokens - usedTokens),
          resetsAt: usageBefore.resetsAt,
        },
      })
      sink.end()
    } catch (error) {
      finished = true
      await this.recordPartialUsage(user, tier, partial)
      if (clientDisconnected) {
        // The stop button or a closed tab: expected, nothing left to send.
        this.logger.log(`Client stopped an AI reply (user ${user.id}).`)
      } else {
        sink.send('error', describeAnthropicError(error, this.logger))
      }
      sink.end()
    }
  }

  /** Records what is known of a reply that did not finish normally. */
  private async recordPartialUsage(
    user: AuthenticatedUser,
    tier: AiTier,
    partial: PartialUsage,
  ): Promise<void> {
    if (!partial.input) return
    const estimatedOutput = Math.ceil(partial.relayedCharacters / ESTIMATED_CHARACTERS_PER_TOKEN)
    await this.usage.recordUsage({
      user,
      tier,
      usageByModel: [
        {
          model: partial.model ?? this.config.models[tier],
          usage: {
            ...partial.input,
            outputTokens: Math.max(partial.input.outputTokens, estimatedOutput),
          },
        },
      ],
      stopReason: null,
      aborted: true,
    })
  }
}
