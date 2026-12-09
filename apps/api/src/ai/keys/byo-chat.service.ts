// POST /ai/chat with a `keyId`: streams a reply from the provider of one of
// the user's own keys, through the same SSE events as the Lokkstep
// assistant (thinking, delta, done, error), so the app handles both alike.
//
// Differences with the Lokkstep-paid path (ai-chat.service.ts), on purpose:
//   - No plan quota check: the provider bills the key owner directly, so
//     these calls never consume the Lokkstep quota. Usage is still recorded,
//     flagged `byo`, with a cost of 0 (Lokkstep pays nothing and charges
//     nothing for it: no markup, no resale).
//   - No Lokkstep system prompt: the user pays for every input token, so
//     only the client's own `system` text is sent.
//   - The `done` event carries `byo: true`, `provider`, `quota: null` and
//     `costEstimateUsd: null`.
//
// The decrypted key lives only in local variables of streamChat and is sent
// to the provider in a header; it is never logged or written anywhere.
import { BadRequestException, HttpException, Inject, Injectable, Logger } from '@nestjs/common'
import type { AuthenticatedUser } from '../../auth/authenticated-user.js'
import { type AiConfig, aiConfig } from '../../config/ai.config.js'
import type { ChatRequestDto } from '../ai.dto.js'
import type { ChatEventSink } from '../ai-chat.service.js'
import type { TokenUsage } from '../ai-pricing.js'
import { AiUsageService } from '../ai-usage.service.js'
import { ProviderKeysService } from './provider-keys.service.js'
import {
  describeProviderHttpError,
  type FetchFunction,
  PROVIDER_FETCH,
  providerUnreachable,
  readBodySafely,
} from './providers/provider-http.js'
import { buildChatRequest, normalizeProviderStream } from './providers/provider-protocols.js'
import { readSseEvents } from './providers/sse-parser.js'

/** Same rule as the Lokkstep path: estimate stopped replies at 3 characters per token. */
const ESTIMATED_CHARACTERS_PER_TOKEN = 3

/** What is known of a reply while it streams. */
type ReplyState = {
  model: string
  inputTokens: number | null
  outputTokens: number | null
  stopReason: string | null
  relayedCharacters: number
}

@Injectable()
export class ByoChatService {
  private readonly logger = new Logger(ByoChatService.name)

  constructor(
    private readonly keys: ProviderKeysService,
    private readonly usage: AiUsageService,
    @Inject(aiConfig.KEY) private readonly config: AiConfig,
    @Inject(PROVIDER_FETCH) private readonly fetchFunction: FetchFunction,
  ) {}

  async streamChat(
    user: AuthenticatedUser,
    request: ChatRequestDto,
    sink: ChatEventSink,
  ): Promise<void> {
    if (!request.keyId) throw new BadRequestException('keyId is required.')
    if (!request.model) throw new BadRequestException('model is required with keyId.')
    if (request.messages.at(-1)?.role !== 'user') {
      throw new BadRequestException('The last message must be from the user.')
    }

    // Permission check + in-memory decryption (throws 404/403/503).
    const { record, provider, apiKey } = await this.keys.resolveForUse(user, request.keyId)
    const providerRequest = buildChatRequest(provider, apiKey, {
      model: request.model,
      messages: request.messages.map((message) => ({
        role: message.role,
        content: message.content,
      })),
      system: request.system,
      maxOutputTokens: this.config.maxOutputTokens,
    })

    const abortController = new AbortController()
    let clientDisconnected = false
    let finished = false
    sink.onClientDisconnect(() => {
      if (finished) return
      clientDisconnected = true
      // Cancels the HTTP request to the provider: generation (and its cost) stops.
      abortController.abort()
    })

    let response: Response
    try {
      response = await this.fetchFunction(providerRequest.url, {
        method: 'POST',
        headers: providerRequest.headers,
        body: providerRequest.body,
        signal: abortController.signal,
      })
    } catch (error) {
      finished = true
      if (clientDisconnected) return
      this.logger.warn(`Could not reach ${provider.id} (${(error as Error).name}).`)
      throw toHttpException(providerUnreachable(provider))
    }

    // Failures before the first byte become a normal HTTP error answer.
    if (!response.ok || !response.body) {
      finished = true
      const bodyText = await readBodySafely(response)
      this.logger.warn(
        `${provider.id} refused a BYO chat with key ${record.id} (HTTP ${response.status}).`,
      )
      throw toHttpException(
        describeProviderHttpError(provider, response.status, response.headers, bodyText, apiKey),
      )
    }

    const state: ReplyState = {
      model: request.model,
      inputTokens: null,
      outputTokens: null,
      stopReason: null,
      relayedCharacters: 0,
    }
    let announcedThinking = false
    let providerError: string | null = null

    sink.open()
    try {
      for await (const event of normalizeProviderStream(
        provider.protocol,
        readSseEvents(response.body),
      )) {
        switch (event.type) {
          case 'thinking':
            if (!announcedThinking) {
              announcedThinking = true
              sink.send('thinking', {})
            }
            break
          case 'delta':
            state.relayedCharacters += event.text.length
            sink.send('delta', { text: event.text })
            break
          case 'usage':
            state.inputTokens = event.inputTokens ?? state.inputTokens
            state.outputTokens = event.outputTokens ?? state.outputTokens
            break
          case 'stop':
            state.stopReason = event.reason
            break
          case 'model':
            state.model = event.model
            break
          case 'error':
            providerError = event.message
            break
        }
        if (providerError) break
      }
      finished = true

      if (providerError) {
        await this.record(user, provider.id, record.id, state, true)
        sink.send('error', {
          statusCode: 502,
          code: 'ai_upstream_error',
          message: `${provider.name} failed during the reply: ${providerError.slice(0, 300)}`,
        })
        sink.end()
        return
      }

      const usage = await this.record(user, provider.id, record.id, state, false)
      await this.keys.markUsed(record.id)
      const totalTokens = usage.inputTokens + usage.outputTokens
      sink.send('done', {
        stopReason: state.stopReason,
        model: state.model,
        usage: { ...usage, totalTokens },
        // The provider bills the key owner; Lokkstep neither pays nor charges.
        costEstimateUsd: null,
        quota: null,
        byo: true,
        provider: provider.id,
      })
      sink.end()
    } catch (error) {
      finished = true
      await this.record(user, provider.id, record.id, state, true)
      if (clientDisconnected) {
        this.logger.log(`Client stopped a BYO reply (user ${user.id}, provider ${provider.id}).`)
      } else {
        this.logger.warn(`BYO stream from ${provider.id} failed: ${(error as Error).name}`)
        sink.send('error', providerUnreachable(provider))
      }
      sink.end()
    }
  }

  /** Records the reply as BYO usage (never counted in the plan quota). */
  private async record(
    user: AuthenticatedUser,
    providerId: string,
    keyId: string,
    state: ReplyState,
    aborted: boolean,
  ): Promise<TokenUsage> {
    const estimatedOutput = Math.ceil(state.relayedCharacters / ESTIMATED_CHARACTERS_PER_TOKEN)
    const usage: TokenUsage = {
      inputTokens: state.inputTokens ?? 0,
      outputTokens: state.outputTokens ?? estimatedOutput,
      cacheCreationInputTokens: 0,
      cacheReadInputTokens: 0,
    }
    await this.usage.recordOwnKeyUsage({
      user,
      provider: providerId,
      providerKeyId: keyId,
      model: state.model,
      usage,
      stopReason: aborted ? null : state.stopReason,
      aborted,
    })
    return usage
  }
}

function toHttpException(body: { statusCode: number }): HttpException {
  return new HttpException(body, body.statusCode)
}
