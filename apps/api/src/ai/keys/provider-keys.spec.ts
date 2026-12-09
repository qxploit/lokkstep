// Unit tests for "bring your own AI key": the vault's encryption, adding
// (with verification), listing, revoking and resolving keys, workspace
// permissions, BYO chats outside the plan quota, and the normalization of
// every provider's streaming format. fetch is a mock and storage is in
// memory: no network, database or real key is used.
import { randomBytes } from 'node:crypto'
import { HttpException, Logger } from '@nestjs/common'
import type { AuthenticatedUser } from '../../auth/authenticated-user.js'
import type { BillingDatabase } from '../../billing/database/billing-database.js'
import { InMemoryBillingStore } from '../../billing/testing/in-memory-billing-store.js'
import type { AiConfig } from '../../config/ai.config.js'
import type { ChatRequestDto } from '../ai.dto.js'
import type { ChatEventSink } from '../ai-chat.service.js'
import { AiConfiguredGuard } from '../ai-configured.guard.js'
import { AiUsageService } from '../ai-usage.service.js'
import type { AiDatabase } from '../database/ai-database.js'
import { InMemoryAiUsageStore } from '../testing/in-memory-ai-usage-store.js'
import { ByoChatService } from './byo-chat.service.js'
import { keyAssociatedData, ProviderKeysService } from './provider-keys.service.js'
import { redactSecret } from './providers/provider-http.js'
import {
  PROVIDER_IDS,
  PROVIDERS,
  type ProviderId,
  parseModelIds,
} from './providers/provider-registry.js'
import { readSseEvents } from './providers/sse-parser.js'
import {
  InMemoryProviderKeyStore,
  InMemoryWorkspaceRoles,
} from './testing/in-memory-provider-key-store.js'
import { createSecretVault } from './vault/create-secret-vault.js'
import {
  InvalidMasterKeyError,
  LocalMasterKeyWrapper,
  parseMasterKey,
  UnknownKeyVersionError,
} from './vault/key-wrapper.js'
import { SecretDecryptionError, SecretVault } from './vault/secret-vault.js'

const MASTER_KEY_BASE64 = randomBytes(32).toString('base64')
/** A fake key, distinctive enough to search for in every output. */
const API_KEY = 'sk-unit-BYO-7f3a9c1e5b2d4f60SECRETVALUE-x9Q2'

const CONFIG: AiConfig = {
  anthropicApiKey: null,
  models: { default: 'claude-opus-5-5', fast: 'claude-sonnet-5-5' },
  effort: { default: 'medium', fast: 'low' },
  maxOutputTokens: 1_000,
  monthlyTokenQuotas: { free: 1_000, pro: 10_000, business: 50_000, max: 100_000 },
  databaseUrl: 'postgres://unit-tests',
  keysMasterKey: MASTER_KEY_BASE64,
}

const ADA: AuthenticatedUser = { id: 'user-ada', email: 'ada@lokkstep.test', roles: ['user'] }
const BOB: AuthenticatedUser = { id: 'user-bob', email: 'bob@lokkstep.test', roles: ['user'] }
const WORKSPACE_ID = '0193f5a2-0000-7000-8000-0000000000aa'

/** A fetch Response streaming `text` in small chunks, to exercise the SSE parser. */
function sseResponse(text: string, chunkSize = 7): Response {
  const bytes = new TextEncoder().encode(text)
  return new Response(
    new ReadableStream<Uint8Array>({
      start(controller) {
        for (let start = 0; start < bytes.length; start += chunkSize) {
          controller.enqueue(bytes.slice(start, start + chunkSize))
        }
        controller.close()
      },
    }),
    { status: 200, headers: { 'Content-Type': 'text/event-stream' } },
  )
}

const jsonResponse = (body: unknown, status = 200) =>
  new Response(JSON.stringify(body), { status, headers: { 'Content-Type': 'application/json' } })

/** `data:` lines of JSON chunks, as OpenAI-style providers send them. */
const dataLines = (chunks: unknown[], done = true) =>
  `${chunks.map((chunk) => `data: ${JSON.stringify(chunk)}\n\n`).join('')}${done ? 'data: [DONE]\n\n' : ''}`

class RecordingSink implements ChatEventSink {
  opened = false
  ended = false
  readonly events: Array<{ event: string; data: unknown }> = []
  open(): void {
    this.opened = true
  }
  send(event: string, data: unknown): void {
    this.events.push({ event, data })
  }
  end(): void {
    this.ended = true
  }
  onClientDisconnect(): void {}
  named(event: string) {
    return this.events.filter((entry) => entry.event === event)
  }
  text(): string {
    return this.named('delta')
      .map((entry) => (entry.data as { text: string }).text)
      .join('')
  }
}

/** Builds the services around in-memory stores and a scripted fetch. */
function setup(options: { fetchResponses?: Array<Response | Error> } = {}) {
  const queue = [...(options.fetchResponses ?? [])]
  const fetchMock = vi.fn(async (_url: string | URL | Request, _init?: RequestInit) => {
    const next = queue.shift()
    if (!next) throw new Error('Unexpected fetch call in test')
    if (next instanceof Error) throw next
    return next
  })
  const keyStore = new InMemoryProviderKeyStore()
  const workspaceRoles = new InMemoryWorkspaceRoles()
  const usageStore = new InMemoryAiUsageStore()
  const database = { store: usageStore, keyStore, workspaceRoles } as unknown as AiDatabase
  const vault = createSecretVault(CONFIG)
  const keys = new ProviderKeysService(vault, database, fetchMock as unknown as typeof fetch)
  const usage = new AiUsageService(CONFIG, database, {
    store: new InMemoryBillingStore(),
  } as unknown as BillingDatabase)
  const byoChat = new ByoChatService(keys, usage, CONFIG, fetchMock as unknown as typeof fetch)
  const queueResponses = (...responses: Array<Response | Error>) => queue.push(...responses)
  return { fetchMock, keyStore, workspaceRoles, usageStore, keys, usage, byoChat, queueResponses }
}

/** Adds a verified personal key for Ada and returns its id. */
async function addKey(
  context: ReturnType<typeof setup>,
  provider: ProviderId,
  user = ADA,
  workspaceId?: string,
): Promise<string> {
  context.queueResponses(jsonResponse({ data: [{ id: 'model-a' }] }))
  const created = await context.keys.addKey(user, {
    provider,
    label: `My ${provider}`,
    apiKey: API_KEY,
    workspaceId,
  })
  return created.id
}

const chatRequest = (keyId: string, model = 'model-x'): ChatRequestDto => ({
  messages: [{ role: 'user', content: 'Hello!' }],
  keyId,
  model,
  system: 'Be brief.',
})

/** Captures everything the Nest logger and the console print during a test. */
function captureLogs(): { output: () => string; restore: () => void } {
  const lines: string[] = []
  const record = (...args: unknown[]) => {
    lines.push(args.map((arg) => (typeof arg === 'string' ? arg : JSON.stringify(arg))).join(' '))
  }
  const spies = [
    vi.spyOn(Logger.prototype, 'log').mockImplementation(record),
    vi.spyOn(Logger.prototype, 'warn').mockImplementation(record),
    vi.spyOn(Logger.prototype, 'error').mockImplementation(record),
    vi.spyOn(Logger.prototype, 'debug').mockImplementation(record),
    vi.spyOn(console, 'log').mockImplementation(record),
    vi.spyOn(console, 'warn').mockImplementation(record),
    vi.spyOn(console, 'error').mockImplementation(record),
  ]
  return {
    output: () => lines.join('\n'),
    restore: () => {
      for (const spy of spies) spy.mockRestore()
    },
  }
}

describe('Secret vault (envelope encryption)', () => {
  const vault = new SecretVault(new LocalMasterKeyWrapper(parseMasterKey(MASTER_KEY_BASE64)))

  it('round-trips a secret and never stores it in clear', async () => {
    const secret = await vault.encrypt(API_KEY, 'row-1')
    expect(secret.ciphertext.toString('utf8')).not.toContain(API_KEY)
    expect(secret.iv).toHaveLength(12)
    expect(secret.authTag).toHaveLength(16)
    expect(secret.keyVersion).toMatch(/^local-[0-9a-f]{16}$/)
    expect(await vault.decrypt(secret, 'row-1')).toBe(API_KEY)
  })

  it('uses a fresh data key and nonce for every secret', async () => {
    const first = await vault.encrypt(API_KEY, 'row-1')
    const second = await vault.encrypt(API_KEY, 'row-1')
    expect(first.ciphertext.equals(second.ciphertext)).toBe(false)
    expect(first.wrappedDataKey.equals(second.wrappedDataKey)).toBe(false)
  })

  it.each([
    ['ciphertext', 'ciphertext'],
    ['auth tag', 'authTag'],
    ['nonce', 'iv'],
    ['wrapped data key', 'wrappedDataKey'],
  ] as const)('detects a tampered %s', async (_name, field) => {
    const secret = await vault.encrypt(API_KEY, 'row-1')
    const altered = Buffer.from(secret[field])
    altered[altered.length - 1] = (altered[altered.length - 1] ?? 0) ^ 0x01
    await expect(vault.decrypt({ ...secret, [field]: altered }, 'row-1')).rejects.toBeInstanceOf(
      SecretDecryptionError,
    )
  })

  it('refuses a ciphertext moved to another row (associated data mismatch)', async () => {
    const secret = await vault.encrypt(API_KEY, 'row-1')
    await expect(vault.decrypt(secret, 'row-2')).rejects.toBeInstanceOf(SecretDecryptionError)
  })

  it('reports a secret stored under another master key clearly', async () => {
    const secret = await vault.encrypt(API_KEY, 'row-1')
    const otherVault = new SecretVault(new LocalMasterKeyWrapper(randomBytes(32)))
    await expect(otherVault.decrypt(secret, 'row-1')).rejects.toBeInstanceOf(UnknownKeyVersionError)
  })

  it('accepts only a 32-byte base64 master key', () => {
    expect(() => parseMasterKey(randomBytes(16).toString('base64'))).toThrow(InvalidMasterKeyError)
    expect(() => parseMasterKey('not base64 at all!')).toThrow(InvalidMasterKeyError)
    expect(parseMasterKey(MASTER_KEY_BASE64)).toHaveLength(32)
  })

  it('switches the vault off (null) without a valid master key, and never logs the value', () => {
    const logs = captureLogs()
    try {
      expect(createSecretVault({ keysMasterKey: null })).toBeNull()
      expect(createSecretVault({ keysMasterKey: 'c2hvcnQ=' })).toBeNull()
      expect(createSecretVault({ keysMasterKey: MASTER_KEY_BASE64 })).toBeInstanceOf(SecretVault)
      expect(logs.output()).not.toContain('c2hvcnQ=')
      expect(logs.output()).not.toContain(MASTER_KEY_BASE64)
    } finally {
      logs.restore()
    }
  })
})

describe('ProviderKeysService', () => {
  it('verifies a key with the provider before storing it, and returns metadata only', async () => {
    const context = setup({ fetchResponses: [jsonResponse({ data: [{ id: 'gpt-x' }] })] })
    const created = await context.keys.addKey(ADA, {
      provider: 'openai',
      label: 'Personal OpenAI',
      apiKey: `  ${API_KEY}  `,
    })

    expect(context.fetchMock).toHaveBeenCalledOnce()
    const [url, init] = context.fetchMock.mock.calls[0] ?? []
    expect(url).toBe('https://api.openai.com/v1/models')
    expect((init?.headers as Record<string, string> | undefined)?.Authorization).toBe(
      `Bearer ${API_KEY}`,
    )

    expect(created).toEqual({
      id: expect.any(String),
      provider: 'openai',
      label: 'Personal OpenAI',
      lastFour: API_KEY.slice(-4),
      workspaceId: null,
      createdAt: expect.any(String),
      lastUsedAt: null,
    })
    expect(JSON.stringify(created)).not.toContain(API_KEY)

    const stored = context.keyStore.rows.get(created.id)
    expect(stored?.secret.ciphertext.toString('utf8')).not.toContain(API_KEY)
    expect(JSON.stringify(stored)).not.toContain(API_KEY)
  })

  it('uses the right verification call and key header for every provider', async () => {
    for (const id of PROVIDER_IDS) {
      const context = setup()
      await addKey(context, id)
      const [url, init] = context.fetchMock.mock.calls[0] ?? []
      expect(url).toBe(PROVIDERS[id].verifyUrl)
      // The key travels in a header, never in the URL.
      expect(String(url)).not.toContain(API_KEY)
      expect(Object.values(init?.headers as Record<string, string>).join(' ')).toContain(API_KEY)
    }
  })

  it('refuses and stores nothing when the provider rejects the key', async () => {
    const context = setup({
      fetchResponses: [
        jsonResponse({ error: { message: `Incorrect API key provided: ${API_KEY}` } }, 401),
      ],
    })
    const failure = (await context.keys
      .addKey(ADA, { provider: 'openai', label: 'Bad', apiKey: API_KEY })
      .catch((error) => error)) as HttpException
    expect(failure.getStatus()).toBe(400)
    expect(failure.getResponse()).toMatchObject({ code: 'ai_key_rejected' })
    expect(JSON.stringify(failure.getResponse())).not.toContain(API_KEY)
    expect(context.keyStore.rows.size).toBe(0)
  })

  it('reports a provider that cannot be reached as a verification failure', async () => {
    const context = setup({ fetchResponses: [new TypeError('fetch failed')] })
    const failure = (await context.keys
      .addKey(ADA, { provider: 'mistral', label: 'M', apiKey: API_KEY })
      .catch((error) => error)) as HttpException
    expect(failure.getStatus()).toBe(502)
    expect(failure.getResponse()).toMatchObject({ code: 'ai_key_verification_failed' })
    expect(context.keyStore.rows.size).toBe(0)
  })

  it('binds each ciphertext to its row', async () => {
    const context = setup()
    const keyId = await addKey(context, 'groq')
    const row = context.keyStore.rows.get(keyId)
    if (!row) throw new Error('key not stored')
    // Pretend the row now belongs to Bob: the associated data no longer matches.
    context.keyStore.rows.set(keyId, { ...row, ownerUserId: BOB.id })
    const failure = (await context.keys.resolveForUse(BOB, keyId).catch((e) => e)) as HttpException
    expect(failure.getStatus()).toBe(503)
    expect(keyAssociatedData(row)).toContain(row.id)
  })

  it('lists personal keys of the caller only, without key material', async () => {
    const context = setup()
    await addKey(context, 'openai', ADA)
    await addKey(context, 'gemini', BOB)
    const adaKeys = await context.keys.listKeys(ADA)
    expect(adaKeys.map((key) => key.provider)).toEqual(['openai'])
    expect(JSON.stringify(adaKeys)).not.toContain(API_KEY)
    expect(Object.keys(adaKeys[0] ?? {}).sort()).toEqual(
      ['createdAt', 'id', 'label', 'lastFour', 'lastUsedAt', 'provider', 'workspaceId'].sort(),
    )
  })

  it('revokes a key: hidden from lists, unusable, material erased; others cannot revoke it', async () => {
    const context = setup()
    const keyId = await addKey(context, 'anthropic')

    const bobAttempt = (await context.keys.revokeKey(BOB, keyId).catch((e) => e)) as HttpException
    expect(bobAttempt.getStatus()).toBe(404)

    await context.keys.revokeKey(ADA, keyId)
    expect(await context.keys.listKeys(ADA)).toEqual([])
    const row = context.keyStore.rows.get(keyId)
    expect(row?.revokedAt).toBeInstanceOf(Date)
    expect(row?.secret.ciphertext).toHaveLength(0)
    expect(row?.secret.wrappedDataKey).toHaveLength(0)

    const use = (await context.keys.resolveForUse(ADA, keyId).catch((e) => e)) as HttpException
    expect(use.getStatus()).toBe(404)
    const again = (await context.keys.revokeKey(ADA, keyId).catch((e) => e)) as HttpException
    expect(again.getStatus()).toBe(404)
  })

  it("never lets another user use someone's personal key", async () => {
    const context = setup()
    const keyId = await addKey(context, 'openai', ADA)
    const failure = (await context.keys.resolveForUse(BOB, keyId).catch((e) => e)) as HttpException
    expect(failure.getStatus()).toBe(404)
  })

  it('answers 503 ai_keys_not_configured without a master key', async () => {
    const context = setup()
    const keys = new ProviderKeysService(
      null,
      {
        store: context.usageStore,
        keyStore: context.keyStore,
        workspaceRoles: context.workspaceRoles,
      } as unknown as AiDatabase,
      context.fetchMock as unknown as typeof fetch,
    )
    const failure = (await keys.listKeys(ADA).catch((e) => e)) as HttpException
    expect(failure.getStatus()).toBe(503)
    expect(failure.getResponse()).toMatchObject({ code: 'ai_keys_not_configured' })
    // The registry is still listed, without models.
    const providers = await keys.listProviders(ADA)
    expect(providers.map((provider) => provider.id)).toEqual([...PROVIDER_IDS])
    expect(providers.every((provider) => provider.models === null)).toBe(true)
  })

  it('lists providers with the models of your key, cached between calls', async () => {
    const context = setup()
    await addKey(context, 'gemini')
    context.queueResponses(
      jsonResponse({
        models: [
          {
            name: 'models/gemini-chat',
            supportedGenerationMethods: ['generateContent', 'streamGenerateContent'],
          },
          { name: 'models/text-embedding', supportedGenerationMethods: ['embedContent'] },
        ],
      }),
    )
    const first = await context.keys.listProviders(ADA)
    const second = await context.keys.listProviders(ADA)
    const gemini = first.find((provider) => provider.id === 'gemini')
    expect(gemini).toMatchObject({ hasKey: true, models: ['gemini-chat'] })
    expect(first.find((provider) => provider.id === 'openai')).toMatchObject({
      hasKey: false,
      models: null,
    })
    expect(second).toEqual(first)
    // One verification call plus ONE models call: the second listing was cached.
    expect(context.fetchMock).toHaveBeenCalledTimes(2)
  })
})

describe('Workspace keys', () => {
  it('lets owners and admins add and use a workspace key, but not plain members', async () => {
    const context = setup()
    context.workspaceRoles.set(WORKSPACE_ID, ADA.id, 'admin')
    context.workspaceRoles.set(WORKSPACE_ID, BOB.id, 'member')

    const keyId = await addKey(context, 'mistral', ADA, WORKSPACE_ID)
    expect((await context.keys.resolveForUse(ADA, keyId)).apiKey).toBe(API_KEY)

    const memberUse = (await context.keys
      .resolveForUse(BOB, keyId)
      .catch((e) => e)) as HttpException
    expect(memberUse.getStatus()).toBe(403)
    expect(memberUse.getResponse()).toMatchObject({ code: 'ai_key_forbidden' })

    context.queueResponses(jsonResponse({ data: [] }))
    const memberAdd = (await context.keys
      .addKey(BOB, { provider: 'openai', label: 'x', apiKey: API_KEY, workspaceId: WORKSPACE_ID })
      .catch((e) => e)) as HttpException
    expect(memberAdd.getStatus()).toBe(403)

    // Promoted to owner: allowed.
    context.workspaceRoles.set(WORKSPACE_ID, BOB.id, 'owner')
    expect((await context.keys.resolveForUse(BOB, keyId)).record.id).toBe(keyId)
    expect((await context.keys.listKeys(BOB, WORKSPACE_ID)).map((key) => key.id)).toEqual([keyId])
  })

  it('hides workspace keys from non-members (404)', async () => {
    const context = setup()
    context.workspaceRoles.set(WORKSPACE_ID, ADA.id, 'owner')
    const keyId = await addKey(context, 'xai', ADA, WORKSPACE_ID)
    const outsider = (await context.keys.resolveForUse(BOB, keyId).catch((e) => e)) as HttpException
    expect(outsider.getStatus()).toBe(404)
    const list = (await context.keys.listKeys(BOB, WORKSPACE_ID).catch((e) => e)) as HttpException
    expect(list.getStatus()).toBe(404)
  })
})

/** Scripted streams per dialect: "Hel" + "lo", with usage 11 in / 5 out. */
const STREAMS = {
  anthropic: [
    'event: message_start\ndata: {"type":"message_start","message":{"model":"claude-x","usage":{"input_tokens":9,"cache_read_input_tokens":2,"output_tokens":1}}}\n\n',
    'event: ping\ndata: {"type":"ping"}\n\n',
    'event: content_block_start\ndata: {"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":""}}\n\n',
    'event: content_block_start\ndata: {"type":"content_block_start","index":1,"content_block":{"type":"text","text":""}}\n\n',
    'event: content_block_delta\ndata: {"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"Hel"}}\n\n',
    'event: content_block_delta\ndata: {"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"lo"}}\n\n',
    'event: message_delta\ndata: {"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":5}}\n\n',
    'event: message_stop\ndata: {"type":"message_stop"}\n\n',
  ].join(''),
  openaiCompatible: dataLines([
    { model: 'served-model', choices: [{ index: 0, delta: { role: 'assistant', content: '' } }] },
    { model: 'served-model', choices: [{ index: 0, delta: { content: 'Hel' } }] },
    {
      model: 'served-model',
      choices: [{ index: 0, delta: { content: 'lo' }, finish_reason: 'stop' }],
    },
    { model: 'served-model', choices: [], usage: { prompt_tokens: 11, completion_tokens: 5 } },
  ]).replaceAll('\n', '\r\n'),
  gemini: dataLines(
    [
      {
        candidates: [
          { content: { role: 'model', parts: [{ text: 'thinking...', thought: true }] } },
        ],
        modelVersion: 'gemini-x',
      },
      {
        candidates: [{ content: { role: 'model', parts: [{ text: 'Hel' }] } }],
        modelVersion: 'gemini-x',
      },
      {
        candidates: [{ content: { role: 'model', parts: [{ text: 'lo' }] }, finishReason: 'STOP' }],
        usageMetadata: { promptTokenCount: 11, candidatesTokenCount: 3, thoughtsTokenCount: 2 },
        modelVersion: 'gemini-x',
      },
    ],
    false,
  ),
  cohere: dataLines(
    [
      { type: 'message-start', id: 'm1', delta: { message: { role: 'assistant' } } },
      {
        type: 'content-start',
        index: 0,
        delta: { message: { content: { type: 'text', text: '' } } },
      },
      { type: 'content-delta', index: 0, delta: { message: { content: { text: 'Hel' } } } },
      { type: 'content-delta', index: 0, delta: { message: { content: { text: 'lo' } } } },
      { type: 'content-end', index: 0 },
      {
        type: 'message-end',
        delta: {
          finish_reason: 'COMPLETE',
          usage: {
            billed_units: { input_tokens: 11, output_tokens: 5 },
            tokens: { input_tokens: 40, output_tokens: 5 },
          },
        },
      },
    ],
    false,
  ),
}

const OPENAI_COMPATIBLE: ProviderId[] = [
  'openai',
  'mistral',
  'xai',
  'deepseek',
  'groq',
  'together',
  'openrouter',
]

describe('BYO chat streaming (normalized to the gateway SSE events)', () => {
  /** Runs one BYO chat and returns the sink plus what was sent to the provider. */
  async function runChat(provider: ProviderId, stream: string) {
    const context = setup()
    const keyId = await addKey(context, provider)
    context.queueResponses(sseResponse(stream))
    const sink = new RecordingSink()
    await context.byoChat.streamChat(ADA, chatRequest(keyId), sink)
    const [url, init] = context.fetchMock.mock.calls[1] ?? []
    return {
      context,
      sink,
      url: String(url),
      headers: init?.headers as Record<string, string>,
      body: JSON.parse(String(init?.body)) as Record<string, unknown>,
    }
  }

  function expectHelloReply(sink: RecordingSink, expected: { stopReason: string; model: string }) {
    expect(sink.opened).toBe(true)
    expect(sink.ended).toBe(true)
    expect(sink.text()).toBe('Hello')
    expect(sink.named('error')).toEqual([])
    const done = sink.named('done')[0]?.data
    expect(done).toEqual({
      stopReason: expected.stopReason,
      model: expected.model,
      usage: {
        inputTokens: 11,
        outputTokens: 5,
        cacheCreationInputTokens: 0,
        cacheReadInputTokens: 0,
        totalTokens: 16,
      },
      costEstimateUsd: null,
      quota: null,
      byo: true,
      provider: expect.any(String),
    })
  }

  it('Anthropic: messages API request and stream', async () => {
    const { sink, url, headers, body } = await runChat('anthropic', STREAMS.anthropic)
    expect(url).toBe('https://api.anthropic.com/v1/messages')
    expect(headers['x-api-key']).toBe(API_KEY)
    expect(headers['anthropic-version']).toBe('2023-06-01')
    expect(body).toMatchObject({
      model: 'model-x',
      stream: true,
      max_tokens: 1_000,
      system: 'Be brief.',
    })
    expect(sink.named('thinking')).toHaveLength(1)
    expectHelloReply(sink, { stopReason: 'end_turn', model: 'claude-x' })
  })

  it.each(OPENAI_COMPATIBLE)('%s: OpenAI-compatible request and stream', async (provider) => {
    const { sink, url, headers, body } = await runChat(provider, STREAMS.openaiCompatible)
    const definition = PROVIDERS[provider]
    expect(url).toBe(definition.chatUrl('model-x'))
    expect(headers.Authorization).toBe(`Bearer ${API_KEY}`)
    expect(body.stream).toBe(true)
    expect(body.messages).toEqual([
      { role: 'system', content: 'Be brief.' },
      { role: 'user', content: 'Hello!' },
    ])
    expect(body[definition.openAi?.maxTokensField ?? 'max_tokens']).toBe(1_000)
    expect('stream_options' in body).toBe(definition.openAi?.includeUsageOption ?? false)
    expectHelloReply(sink, { stopReason: 'stop', model: 'served-model' })
  })

  it('reads usage from the last content chunk (DeepSeek) and from x_groq (Groq)', async () => {
    const deepseek = await runChat(
      'deepseek',
      dataLines([
        { model: 'deepseek-x', choices: [{ index: 0, delta: { reasoning_content: 'hmm' } }] },
        { model: 'deepseek-x', choices: [{ index: 0, delta: { content: 'Hel' } }] },
        {
          model: 'deepseek-x',
          choices: [{ index: 0, delta: { content: 'lo' }, finish_reason: 'stop' }],
          usage: { prompt_tokens: 11, completion_tokens: 5 },
        },
      ]),
    )
    expect(deepseek.sink.named('thinking')).toHaveLength(1)
    expectHelloReply(deepseek.sink, { stopReason: 'stop', model: 'deepseek-x' })

    const groq = await runChat(
      'groq',
      dataLines([
        { model: 'groq-x', choices: [{ index: 0, delta: { content: 'Hello' } }] },
        {
          model: 'groq-x',
          choices: [{ index: 0, delta: {}, finish_reason: 'stop' }],
          x_groq: { usage: { prompt_tokens: 11, completion_tokens: 5 } },
        },
      ]),
    )
    expectHelloReply(groq.sink, { stopReason: 'stop', model: 'groq-x' })
  })

  it('skips OpenRouter keep-alive comments and reports its mid-stream errors', async () => {
    const { sink, context } = await runChat(
      'openrouter',
      `: OPENROUTER PROCESSING\n\n${dataLines(
        [
          { model: 'or-x', choices: [{ index: 0, delta: { content: 'Hel' } }] },
          {
            error: { code: 502, message: 'Upstream provider down' },
            choices: [{ index: 0, delta: {}, finish_reason: 'error' }],
          },
        ],
        false,
      )}`,
    )
    expect(sink.text()).toBe('Hel')
    expect(sink.named('done')).toEqual([])
    expect(sink.named('error')[0]?.data).toMatchObject({
      code: 'ai_upstream_error',
      message: expect.stringContaining('Upstream provider down'),
    })
    expect(context.usageStore.events[0]).toMatchObject({ byo: true, aborted: true })
  })

  it('Gemini: generateContent request (key in header, model in path) and stream', async () => {
    const { sink, url, headers, body } = await runChat('gemini', STREAMS.gemini)
    expect(url).toBe(
      'https://generativelanguage.googleapis.com/v1beta/models/model-x:streamGenerateContent?alt=sse',
    )
    expect(headers['x-goog-api-key']).toBe(API_KEY)
    expect(body).toEqual({
      contents: [{ role: 'user', parts: [{ text: 'Hello!' }] }],
      systemInstruction: { parts: [{ text: 'Be brief.' }] },
      generationConfig: { maxOutputTokens: 1_000 },
    })
    expect(sink.named('thinking')).toHaveLength(1)
    // The thought part is never shown as answer text.
    expectHelloReply(sink, { stopReason: 'STOP', model: 'gemini-x' })
  })

  it('Cohere: chat v2 request and stream (billed units)', async () => {
    const { sink, url, body } = await runChat('cohere', STREAMS.cohere)
    expect(url).toBe('https://api.cohere.com/v2/chat')
    expect(body).toMatchObject({ model: 'model-x', stream: true, max_tokens: 1_000 })
    expectHelloReply(sink, { stopReason: 'COMPLETE', model: 'model-x' })
  })

  it('does not count BYO replies against the plan quota, even when it is used up', async () => {
    const context = setup()
    // Ada's Free quota (1,000 tokens) is already used up by the Lokkstep assistant.
    await context.usageStore.insertUsageEvent({
      fusionAuthUserId: ADA.id,
      model: 'claude-opus-5-5',
      tier: 'default',
      inputTokens: 1_000,
      outputTokens: 0,
      cacheCreationInputTokens: 0,
      cacheReadInputTokens: 0,
      costEstimateMicroUsd: 4_000,
      stopReason: 'end_turn',
      aborted: false,
    })
    await expect(context.usage.assertWithinQuota(ADA)).rejects.toBeInstanceOf(HttpException)

    const keyId = await addKey(context, 'openai')
    context.queueResponses(sseResponse(STREAMS.openaiCompatible))
    const sink = new RecordingSink()
    await context.byoChat.streamChat(ADA, chatRequest(keyId), sink)

    expect(sink.text()).toBe('Hello')
    expect(context.usageStore.events.at(-1)).toMatchObject({
      byo: true,
      provider: 'openai',
      providerKeyId: keyId,
      tier: 'byo',
      inputTokens: 11,
      outputTokens: 5,
      costEstimateMicroUsd: 0,
      aborted: false,
    })
    // The plan usage still shows only the Lokkstep-paid tokens.
    const usage = await context.usage.getMonthlyUsage(ADA)
    expect(usage.usedTokens).toBe(1_000)
    expect(usage.requests).toBe(1)
    expect(context.keyStore.rows.get(keyId)?.lastUsedAt).toBeInstanceOf(Date)
  })

  it('maps a provider refusal before the stream to an HTTP error, with the key redacted', async () => {
    const context = setup()
    const keyId = await addKey(context, 'openai')
    context.queueResponses(
      jsonResponse({ error: { message: `model not found for key ${API_KEY}` } }, 404),
    )
    const sink = new RecordingSink()
    const failure = (await context.byoChat
      .streamChat(ADA, chatRequest(keyId), sink)
      .catch((error) => error)) as HttpException
    expect(failure.getStatus()).toBe(400)
    expect(failure.getResponse()).toMatchObject({ code: 'ai_invalid_request' })
    expect(JSON.stringify(failure.getResponse())).not.toContain(API_KEY)
    expect(sink.opened).toBe(false)
  })

  it('maps a provider rate limit to 503 (never 429, which means "plan quota used up")', async () => {
    const context = setup()
    const keyId = await addKey(context, 'groq')
    context.queueResponses(new Response('{}', { status: 429, headers: { 'retry-after': '3' } }))
    const failure = (await context.byoChat
      .streamChat(ADA, chatRequest(keyId), new RecordingSink())
      .catch((error) => error)) as HttpException
    expect(failure.getStatus()).toBe(503)
    expect(failure.getResponse()).toMatchObject({ code: 'ai_rate_limited', retryAfterSeconds: 3 })
  })

  it('requires a model with a keyId', async () => {
    const context = setup()
    const keyId = await addKey(context, 'openai')
    await expect(
      context.byoChat.streamChat(
        ADA,
        { ...chatRequest(keyId), model: undefined },
        new RecordingSink(),
      ),
    ).rejects.toBeInstanceOf(HttpException)
  })

  it('never puts the key in responses, SSE events or logs', async () => {
    const logs = captureLogs()
    try {
      const context = setup({ fetchResponses: [jsonResponse({ data: [{ id: 'claude-x' }] })] })
      const created = await context.keys.addKey(ADA, {
        provider: 'anthropic',
        label: 'Mine',
        apiKey: API_KEY,
      })
      const listed = await context.keys.listKeys(ADA)
      context.queueResponses(sseResponse(STREAMS.anthropic))
      const sink = new RecordingSink()
      await context.byoChat.streamChat(ADA, chatRequest(created.id), sink)
      context.queueResponses(jsonResponse({ error: { message: `bad key ${API_KEY}` } }, 401))
      const rejected = await context.byoChat
        .streamChat(ADA, chatRequest(created.id), new RecordingSink())
        .catch((error: HttpException) => error.getResponse())
      await context.keys.revokeKey(ADA, created.id)

      const everything = JSON.stringify({ created, listed, events: sink.events, rejected })
      expect(everything).not.toContain(API_KEY)
      expect(everything).not.toContain(API_KEY.slice(0, 20))
      expect(logs.output()).not.toContain(API_KEY)
      expect(logs.output()).not.toContain(API_KEY.slice(4, 24))
    } finally {
      logs.restore()
    }
  })
})

describe('Helpers', () => {
  it('lets a BYO chat through the "AI configured" guard without Lokkstep\'s Anthropic key', () => {
    const guard = new AiConfiguredGuard(null, {
      store: new InMemoryAiUsageStore(),
    } as unknown as AiDatabase)
    const contextWithBody = (body: unknown) =>
      ({ switchToHttp: () => ({ getRequest: () => ({ body }) }) }) as never
    expect(guard.canActivate(contextWithBody({ keyId: 'k', model: 'm', messages: [] }))).toBe(true)
    expect(() => guard.canActivate(contextWithBody({ messages: [] }))).toThrow(HttpException)
  })

  it('parses SSE with CRLF, comments, multi-line data and no final blank line', async () => {
    const encoder = new TextEncoder()
    async function* chunks() {
      yield encoder.encode(': comment\r\nevent: a\r\ndata: one\r')
      yield encoder.encode('\ndata: two\r\n\r\ndata: last')
    }
    const events = []
    for await (const event of readSseEvents(chunks())) events.push(event)
    expect(events).toEqual([
      { event: 'a', data: 'one\ntwo' },
      { event: null, data: 'last' },
    ])
  })

  it('reads model ids from every models list shape', () => {
    expect(parseModelIds('data-ids', { data: [{ id: 'a' }, { id: 'b' }] })).toEqual(['a', 'b'])
    expect(parseModelIds('data-ids', [{ id: 'c' }])).toEqual(['c'])
    expect(
      parseModelIds('cohere', {
        models: [
          { name: 'command-x', endpoints: ['chat', 'generate'] },
          { name: 'embed-x', endpoints: ['embed'] },
        ],
      }),
    ).toEqual(['command-x'])
    expect(parseModelIds('gemini', { nope: true })).toEqual([])
  })

  it('redacts the key and long fragments of it', () => {
    const text = `key ${API_KEY} or masked ${API_KEY.slice(0, 14)}...`
    const redacted = redactSecret(text, API_KEY)
    expect(redacted).not.toContain(API_KEY)
    expect(redacted).not.toContain(API_KEY.slice(0, 12))
  })
})
