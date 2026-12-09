// Unit tests for the AI module: SSE relay, client abort, quota enforcement,
// "not configured" answers, usage recording and error mapping. The Anthropic
// client is a mock object that replays scripted stream events, and storage
// is in memory, so no network, API key or database is used.
import Anthropic from '@anthropic-ai/sdk'
import { BadRequestException, HttpException } from '@nestjs/common'
import type { AuthenticatedUser } from '../auth/authenticated-user.js'
import type { BillingDatabase } from '../billing/database/billing-database.js'
import { InMemoryBillingStore } from '../billing/testing/in-memory-billing-store.js'
import type { AiConfig } from '../config/ai.config.js'
import type { ChatRequestDto } from './ai.dto.js'
import {
  AiChatService,
  buildSystemBlocks,
  type ChatEventSink,
  SERVER_SIDE_FALLBACK_BETA,
} from './ai-chat.service.js'
import { AiConfiguredGuard } from './ai-configured.guard.js'
import { estimateCostMicroUsd } from './ai-pricing.js'
import { LOKKSTEP_ASSISTANT_SYSTEM_PROMPT } from './ai-system-prompt.js'
import { AiUsageService, currentQuotaPeriod, planFromSubscription } from './ai-usage.service.js'
import { createAnthropicClient } from './anthropic-client.js'
import type { AiDatabase } from './database/ai-database.js'
import { InMemoryAiUsageStore } from './testing/in-memory-ai-usage-store.js'

const CONFIG: AiConfig = {
  anthropicApiKey: 'sk-ant-unit-tests-only',
  models: { default: 'claude-opus-5-5', fast: 'claude-sonnet-5-5' },
  effort: { default: 'medium', fast: 'low' },
  maxOutputTokens: 16_000,
  monthlyTokenQuotas: { free: 1_000, pro: 10_000, business: 50_000, max: 100_000 },
  databaseUrl: 'postgres://unit-tests',
  keysMasterKey: null,
}

const USER: AuthenticatedUser = {
  id: '00000000-0000-0000-0000-0000000000aa',
  email: 'ada@lokkstep.test',
  roles: ['user'],
}

const REQUEST: ChatRequestDto = { messages: [{ role: 'user', content: 'Hello!' }] }

/** Usage the scripted API reports for a finished reply. */
const FINAL_USAGE = {
  input_tokens: 20,
  output_tokens: 7,
  cache_creation_input_tokens: 600,
  cache_read_input_tokens: 0,
  iterations: null,
}

/** The stream events of a short reply: thinking, then "Hi there", then the end. */
function scriptedEvents(): unknown[] {
  return [
    {
      type: 'message_start',
      message: {
        model: 'claude-opus-5-5',
        usage: {
          input_tokens: 20,
          output_tokens: 1,
          cache_creation_input_tokens: 600,
          cache_read_input_tokens: 0,
        },
      },
    },
    { type: 'content_block_start', index: 0, content_block: { type: 'thinking', thinking: '' } },
    { type: 'content_block_stop', index: 0 },
    { type: 'content_block_start', index: 1, content_block: { type: 'text', text: '' } },
    { type: 'content_block_delta', index: 1, delta: { type: 'text_delta', text: 'Hi' } },
    { type: 'content_block_delta', index: 1, delta: { type: 'text_delta', text: ' there' } },
    { type: 'content_block_stop', index: 1 },
    { type: 'message_delta', delta: { stop_reason: 'end_turn' }, usage: { output_tokens: 7 } },
    { type: 'message_stop' },
  ]
}

/**
 * Stand-in for the SDK's BetaMessageStream: replays events; can fail at a
 * given point, or pause before an event until the test releases it, so a
 * client disconnect can happen mid-reply. abort() behaves like the SDK:
 * the pending read rejects with APIUserAbortError.
 */
class ScriptedStream {
  aborted = false
  private rejectPending: ((error: unknown) => void) | null = null

  constructor(
    private readonly events: unknown[],
    private readonly options: {
      failBeforeIndex?: number
      failure?: unknown
      pauseBeforeIndex?: number
    } = {},
  ) {}

  abort(): void {
    this.aborted = true
    this.rejectPending?.(new Anthropic.APIUserAbortError())
  }

  async *[Symbol.asyncIterator](): AsyncGenerator<unknown> {
    for (const [index, event] of this.events.entries()) {
      if (this.aborted) throw new Anthropic.APIUserAbortError()
      if (index === this.options.failBeforeIndex) throw this.options.failure
      if (index === this.options.pauseBeforeIndex) {
        // Wait forever unless aborted (the test disconnects the client).
        await new Promise((_resolve, reject) => {
          this.rejectPending = reject
        })
      }
      yield event
    }
  }

  async finalMessage(): Promise<unknown> {
    return { model: 'claude-opus-5-5', stop_reason: 'end_turn', usage: FINAL_USAGE }
  }
}

/** Records everything the service writes, like an HTTP response would. */
class RecordingSink implements ChatEventSink {
  opened = false
  ended = false
  readonly events: Array<{ event: string; data: unknown }> = []
  private disconnectListener: (() => void) | null = null

  open(): void {
    this.opened = true
  }
  send(event: string, data: unknown): void {
    this.events.push({ event, data })
  }
  end(): void {
    this.ended = true
  }
  onClientDisconnect(listener: () => void): void {
    this.disconnectListener = listener
  }
  /** Simulates the browser closing the connection (stop button). */
  disconnect(): void {
    this.disconnectListener?.()
  }
  named(event: string) {
    return this.events.filter((entry) => entry.event === event)
  }
}

/** Builds the service around a mock client whose stream() returns `stream`. */
function buildService(
  stream: ScriptedStream,
  options: {
    config?: AiConfig
    usageStore?: InMemoryAiUsageStore
    billingStore?: InMemoryBillingStore
  } = {},
) {
  const streamMock = vi.fn((_params: unknown) => stream)
  const anthropic = { beta: { messages: { stream: streamMock } } } as unknown as Anthropic
  const usageStore = options.usageStore ?? new InMemoryAiUsageStore()
  const billingStore = options.billingStore ?? new InMemoryBillingStore()
  const config = options.config ?? CONFIG
  const usage = new AiUsageService(
    config,
    { store: usageStore } as unknown as AiDatabase,
    { store: billingStore } as unknown as BillingDatabase,
  )
  const service = new AiChatService(anthropic, config, usage)
  return { service, streamMock, usageStore, billingStore, usage }
}

/** The parts of the stream() parameters the tests check. */
type StreamParams = {
  model: string
  betas: string[]
  fallbacks: unknown
  output_config: unknown
  system: unknown[]
  metadata: { user_id: string }
}

/** The parts of the `done` event data the tests check. */
type DoneEventData = { stopReason: string; usage: unknown; quota: unknown }

/** Lets pending promise callbacks run. */
const flushPromises = () => new Promise((resolve) => setTimeout(resolve, 0))

describe('AiChatService.streamChat', () => {
  it('relays thinking and text deltas as SSE events, then a done event with usage', async () => {
    const { service, streamMock, usageStore } = buildService(new ScriptedStream(scriptedEvents()))
    const sink = new RecordingSink()

    await service.streamChat(USER, REQUEST, sink)

    expect(sink.opened).toBe(true)
    expect(sink.ended).toBe(true)
    expect(sink.events.map((entry) => entry.event)).toEqual(['thinking', 'delta', 'delta', 'done'])
    expect(sink.named('delta').map((entry) => entry.data)).toEqual([
      { text: 'Hi' },
      { text: ' there' },
    ])

    const done = sink.named('done')[0]?.data as DoneEventData
    expect(done.stopReason).toBe('end_turn')
    expect(done.usage).toEqual({
      inputTokens: 20,
      outputTokens: 7,
      cacheCreationInputTokens: 600,
      cacheReadInputTokens: 0,
      totalTokens: 627,
    })
    expect(done.quota).toMatchObject({
      plan: 'free',
      quotaTokens: 1_000,
      usedTokens: 627,
      remainingTokens: 373,
    })

    // Request shape: tier model, fallback beta, cached stable system prompt.
    const params = streamMock.mock.calls[0]?.[0] as StreamParams
    expect(params.model).toBe('claude-opus-5-5')
    expect(params.betas).toEqual([SERVER_SIDE_FALLBACK_BETA])
    expect(params.fallbacks).toBe('default')
    expect(params.output_config).toEqual({ effort: 'medium' })
    expect(params.system[0]).toEqual({
      type: 'text',
      text: LOKKSTEP_ASSISTANT_SYSTEM_PROMPT,
      cache_control: { type: 'ephemeral' },
    })
    expect(params.metadata.user_id).not.toContain(USER.id)

    // Usage recorded once, with the cost estimate at Opus 5.5 list prices.
    expect(usageStore.events).toHaveLength(1)
    expect(usageStore.events[0]).toMatchObject({
      fusionAuthUserId: USER.id,
      model: 'claude-opus-5-5',
      tier: 'default',
      inputTokens: 20,
      outputTokens: 7,
      cacheCreationInputTokens: 600,
      aborted: false,
      stopReason: 'end_turn',
      // 20 x $4 + 7 x $20 + 600 x $5 per MTok = 3,220 micro-USD.
      costEstimateMicroUsd: 3_220,
    })
  })

  it('uses the fast tier model and effort when asked', async () => {
    const { service, streamMock } = buildService(new ScriptedStream(scriptedEvents()))
    await service.streamChat(USER, { ...REQUEST, tier: 'fast' }, new RecordingSink())
    const params = streamMock.mock.calls[0]?.[0] as StreamParams
    expect(params.model).toBe('claude-sonnet-5-5')
    expect(params.output_config).toEqual({ effort: 'low' })
  })

  it('aborts the upstream request when the client disconnects, and records the partial usage', async () => {
    // Pause before the 2nd text delta (index 5), as if the model were still writing.
    const stream = new ScriptedStream(scriptedEvents(), { pauseBeforeIndex: 5 })
    const { service, usageStore } = buildService(stream)
    const sink = new RecordingSink()

    const running = service.streamChat(USER, REQUEST, sink)
    await flushPromises()
    expect(sink.named('delta')).toHaveLength(1)

    sink.disconnect()
    await running

    expect(stream.aborted).toBe(true)
    expect(sink.named('done')).toHaveLength(0)
    expect(sink.named('error')).toHaveLength(0)
    expect(usageStore.events).toHaveLength(1)
    expect(usageStore.events[0]).toMatchObject({
      aborted: true,
      stopReason: null,
      inputTokens: 20,
      cacheCreationInputTokens: 600,
      // "Hi" = 2 characters -> estimated 1 token, never below what message_start reported.
      outputTokens: 1,
    })
  })

  it('refuses with 429 before calling Anthropic when the monthly quota is used up', async () => {
    const usageStore = new InMemoryAiUsageStore()
    await usageStore.insertUsageEvent({
      fusionAuthUserId: USER.id,
      model: 'claude-opus-5-5',
      tier: 'default',
      inputTokens: 900,
      outputTokens: 100,
      cacheCreationInputTokens: 0,
      cacheReadInputTokens: 0,
      costEstimateMicroUsd: 5_600,
      stopReason: 'end_turn',
      aborted: false,
    })
    const { service, streamMock } = buildService(new ScriptedStream(scriptedEvents()), {
      usageStore,
    })
    const sink = new RecordingSink()

    const failure = await service.streamChat(USER, REQUEST, sink).catch((error: unknown) => error)

    expect(failure).toBeInstanceOf(HttpException)
    const exception = failure as HttpException
    expect(exception.getStatus()).toBe(429)
    expect(exception.getResponse()).toMatchObject({
      code: 'ai_quota_exhausted',
      plan: 'free',
      quotaTokens: 1_000,
      usedTokens: 1_000,
    })
    expect(streamMock).not.toHaveBeenCalled()
    expect(sink.opened).toBe(false)
  })

  it("applies the paid plan's quota from the billing subscription", async () => {
    const usageStore = new InMemoryAiUsageStore()
    await usageStore.insertUsageEvent({
      fusionAuthUserId: USER.id,
      model: 'claude-opus-5-5',
      tier: 'default',
      inputTokens: 5_000,
      outputTokens: 0,
      cacheCreationInputTokens: 0,
      cacheReadInputTokens: 0,
      costEstimateMicroUsd: 0,
      stopReason: 'end_turn',
      aborted: false,
    })
    const billingStore = new InMemoryBillingStore()
    await billingStore.upsertSubscription({
      stripeSubscriptionId: 'sub_test',
      fusionAuthUserId: USER.id,
      stripeCustomerId: 'cus_test',
      status: 'active',
      priceLookupKey: 'lokkstep_business_yearly',
      stripePriceId: 'price_test',
      seats: 3,
      currentPeriodEnd: null,
      cancelAtPeriodEnd: false,
    })
    const { service, streamMock } = buildService(new ScriptedStream(scriptedEvents()), {
      usageStore,
      billingStore,
    })

    // 5,000 tokens is over the Free quota (1,000) but within Business (50,000).
    await service.streamChat(USER, REQUEST, new RecordingSink())
    expect(streamMock).toHaveBeenCalledOnce()
  })

  it('maps an upstream rate limit before the first event to a 503 HTTP error', async () => {
    const rateLimit = Anthropic.APIError.generate(
      429,
      { type: 'error', error: { type: 'rate_limit_error', message: 'Too many requests' } },
      undefined,
      new Headers({ 'retry-after': '7' }),
    )
    const { service, usageStore } = buildService(
      new ScriptedStream(scriptedEvents(), { failBeforeIndex: 0, failure: rateLimit }),
    )
    const sink = new RecordingSink()

    const failure = (await service
      .streamChat(USER, REQUEST, sink)
      .catch((error) => error)) as HttpException

    expect(failure.getStatus()).toBe(503)
    expect(failure.getResponse()).toMatchObject({ code: 'ai_rate_limited', retryAfterSeconds: 7 })
    expect(sink.opened).toBe(false)
    expect(usageStore.events).toHaveLength(0)
  })

  it('maps an invalid request to 400 with the API explanation', async () => {
    const invalid = Anthropic.APIError.generate(
      400,
      { type: 'error', error: { type: 'invalid_request_error', message: 'prompt is too long' } },
      undefined,
      new Headers(),
    )
    const { service } = buildService(
      new ScriptedStream(scriptedEvents(), { failBeforeIndex: 0, failure: invalid }),
    )
    const failure = (await service
      .streamChat(USER, REQUEST, new RecordingSink())
      .catch((error) => error)) as HttpException
    expect(failure.getStatus()).toBe(400)
    expect(failure.getResponse()).toMatchObject({ code: 'ai_invalid_request' })
  })

  it('sends an SSE error event when the API fails after the reply started', async () => {
    // Built the way the SDK builds an `error` event received mid-stream:
    // no HTTP status, only the API error type.
    const overloaded = new Anthropic.APIError(
      undefined,
      { type: 'error', error: { type: 'overloaded_error', message: 'Overloaded' } },
      undefined,
      new Headers(),
      'overloaded_error',
    )
    const { service, usageStore } = buildService(
      new ScriptedStream(scriptedEvents(), { failBeforeIndex: 5, failure: overloaded }),
    )
    const sink = new RecordingSink()

    await service.streamChat(USER, REQUEST, sink)

    expect(sink.opened).toBe(true)
    expect(sink.ended).toBe(true)
    expect(sink.named('error')[0]?.data).toMatchObject({ statusCode: 503, code: 'ai_overloaded' })
    expect(usageStore.events[0]).toMatchObject({ aborted: true })
  })

  it('rejects a conversation that does not end with a user message', async () => {
    const { service, streamMock } = buildService(new ScriptedStream(scriptedEvents()))
    await expect(
      service.streamChat(
        USER,
        {
          messages: [
            { role: 'user', content: 'Hi' },
            { role: 'assistant', content: 'Hello' },
          ],
        },
        new RecordingSink(),
      ),
    ).rejects.toBeInstanceOf(BadRequestException)
    expect(streamMock).not.toHaveBeenCalled()
  })
})

describe('AI not configured', () => {
  it('creates no client without ANTHROPIC_API_KEY', () => {
    expect(createAnthropicClient({ ...CONFIG, anthropicApiKey: null })).toBeNull()
  })

  it('answers 503 ai_not_configured when there is no client', () => {
    const guard = new AiConfiguredGuard(null, {
      store: new InMemoryAiUsageStore(),
    } as unknown as AiDatabase)
    const failure = (() => {
      try {
        guard.canActivate()
      } catch (error) {
        return error as HttpException
      }
      return null
    })()
    expect(failure?.getStatus()).toBe(503)
    expect(failure?.getResponse()).toMatchObject({ code: 'ai_not_configured' })
  })

  it('answers 503 when there is no database to meter usage', () => {
    const client = createAnthropicClient(CONFIG)
    const guard = new AiConfiguredGuard(client, { store: null } as unknown as AiDatabase)
    expect(() => guard.canActivate()).toThrow(HttpException)
  })

  it('lets requests through when configured', () => {
    const guard = new AiConfiguredGuard(createAnthropicClient(CONFIG), {
      store: new InMemoryAiUsageStore(),
    } as unknown as AiDatabase)
    expect(guard.canActivate()).toBe(true)
  })
})

describe('AI usage helpers', () => {
  it('maps subscriptions to plans', () => {
    const subscription = (status: string, priceLookupKey: string | null) => ({
      stripeSubscriptionId: 'sub',
      fusionAuthUserId: USER.id,
      stripeCustomerId: 'cus',
      status,
      priceLookupKey,
      stripePriceId: null,
      seats: 1,
      currentPeriodEnd: null,
      cancelAtPeriodEnd: false,
    })
    expect(planFromSubscription(null)).toBe('free')
    expect(planFromSubscription(subscription('trialing', 'lokkstep_pro_monthly'))).toBe('pro')
    expect(planFromSubscription(subscription('active', 'lokkstep_max_yearly'))).toBe('max')
    expect(planFromSubscription(subscription('unpaid', 'lokkstep_max_yearly'))).toBe('free')
    expect(planFromSubscription(subscription('active', 'something_else'))).toBe('free')
  })

  it('computes the monthly period in UTC', () => {
    const period = currentQuotaPeriod(new Date('2026-12-31T23:30:00Z'))
    expect(period.start.toISOString()).toBe('2026-12-01T00:00:00.000Z')
    expect(period.end.toISOString()).toBe('2027-01-01T00:00:00.000Z')
  })

  it('prices unknown models at the highest known rate rather than for free', () => {
    const usage = {
      inputTokens: 1_000_000,
      outputTokens: 0,
      cacheCreationInputTokens: 0,
      cacheReadInputTokens: 0,
    }
    expect(estimateCostMicroUsd('claude-opus-5-5', usage)).toBe(4_000_000)
    expect(estimateCostMicroUsd('some-future-model', usage)).toBe(5_000_000)
  })

  it('keeps client instructions after the cached system block', () => {
    const blocks = buildSystemBlocks('Answer in French.')
    expect(blocks).toHaveLength(2)
    expect(blocks[0]?.cache_control).toEqual({ type: 'ephemeral' })
    expect(blocks[1]?.cache_control).toBeUndefined()
    expect(blocks[1]?.text).toContain('Answer in French.')
  })
})
