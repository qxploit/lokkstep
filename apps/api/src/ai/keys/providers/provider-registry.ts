// The AI providers a user can bring their own API key for: official REST
// endpoints, how the key is sent, the cheap call used to check a key when it
// is added, and which streaming dialect each one speaks.
//
// Every entry was checked against the provider's official API reference on
// 2026-12-08 (URLs in `docsUrl`). Keys are always sent in a header, never in
// a URL, so they cannot end up in proxy or access logs.
//
// Compliance (see apps/api/AI_KEYS.md): a key is used only for its owner (or
// the workspace that owns it) and the provider bills the key owner directly.
// Lokkstep never resells, shares or pools keys, and never offers a consumer
// "Sign in with ..." login for any of these providers.

/** Streaming dialects; each has a request builder and a stream normalizer. */
export type ProviderProtocol = 'anthropic' | 'openai-compatible' | 'gemini' | 'cohere'

export const PROVIDER_IDS = [
  'anthropic',
  'openai',
  'gemini',
  'mistral',
  'xai',
  'deepseek',
  'cohere',
  'groq',
  'together',
  'openrouter',
] as const
export type ProviderId = (typeof PROVIDER_IDS)[number]

/** How the models list answer is shaped, so model ids can be read from it. */
type ModelsListShape =
  /** { data: [{ id }] } (OpenAI style), or a bare [{ id }] array (seen on Mistral and Together). */
  | 'data-ids'
  /** { models: [{ name: "models/<id>", supportedGenerationMethods }] }. */
  | 'gemini'
  /** { models: [{ name, endpoints }] }. */
  | 'cohere'

export type ProviderDefinition = {
  id: ProviderId
  /** Display name. Provider names are shown as plain text, never as Lokkstep branding. */
  name: string
  protocol: ProviderProtocol
  /** Official API reference the entry was checked against. */
  docsUrl: string
  /** Headers that carry the key (plus required version headers). */
  authHeaders(apiKey: string): Record<string, string>
  /** Authenticated GET that succeeds only with a valid key (used on add). */
  verifyUrl: string
  /** GET that lists the models (authenticated with the same headers). */
  modelsUrl: string
  modelsShape: ModelsListShape
  /** Streaming chat endpoint for a model. */
  chatUrl(model: string): string
  /**
   * OpenAI-compatible only: the request field for the output token limit
   * (OpenAI's current models want max_completion_tokens) and whether
   * stream_options.include_usage must be sent to get token counts.
   */
  openAi?: { maxTokensField: 'max_tokens' | 'max_completion_tokens'; includeUsageOption: boolean }
}

const bearer = (apiKey: string): Record<string, string> => ({
  Authorization: `Bearer ${apiKey}`,
})

export const PROVIDERS: Readonly<Record<ProviderId, ProviderDefinition>> = {
  anthropic: {
    id: 'anthropic',
    name: 'Anthropic',
    protocol: 'anthropic',
    docsUrl: 'https://platform.claude.com/docs/en/api/overview',
    // x-api-key is still accepted next to the newer Bearer form. Version
    // 2023-06-01 is still valid and keeps sampling parameters accepted.
    authHeaders: (apiKey) => ({ 'x-api-key': apiKey, 'anthropic-version': '2023-06-01' }),
    verifyUrl: 'https://api.anthropic.com/v1/models?limit=1',
    modelsUrl: 'https://api.anthropic.com/v1/models?limit=1000',
    modelsShape: 'data-ids',
    chatUrl: () => 'https://api.anthropic.com/v1/messages',
  },
  openai: {
    id: 'openai',
    name: 'OpenAI',
    protocol: 'openai-compatible',
    docsUrl: 'https://developers.openai.com/api/reference/resources/chat',
    authHeaders: bearer,
    verifyUrl: 'https://api.openai.com/v1/models',
    modelsUrl: 'https://api.openai.com/v1/models',
    modelsShape: 'data-ids',
    chatUrl: () => 'https://api.openai.com/v1/chat/completions',
    openAi: { maxTokensField: 'max_completion_tokens', includeUsageOption: true },
  },
  gemini: {
    id: 'gemini',
    name: 'Google Gemini API',
    protocol: 'gemini',
    docsUrl: 'https://aistudio.google.com/api-reference/generate-content',
    authHeaders: (apiKey) => ({ 'x-goog-api-key': apiKey }),
    verifyUrl: 'https://generativelanguage.googleapis.com/v1beta/models?pageSize=1',
    modelsUrl: 'https://generativelanguage.googleapis.com/v1beta/models?pageSize=1000',
    modelsShape: 'gemini',
    chatUrl: (model) =>
      `https://generativelanguage.googleapis.com/v1beta/models/${encodeURIComponent(model)}:streamGenerateContent?alt=sse`,
  },
  mistral: {
    id: 'mistral',
    name: 'Mistral AI',
    protocol: 'openai-compatible',
    docsUrl: 'https://docs.mistral.ai/api/endpoint/chat',
    authHeaders: bearer,
    verifyUrl: 'https://api.mistral.ai/v1/models',
    modelsUrl: 'https://api.mistral.ai/v1/models',
    modelsShape: 'data-ids',
    chatUrl: () => 'https://api.mistral.ai/v1/chat/completions',
    // stream_options is not documented by Mistral: not sent, usage is read
    // from whichever chunk carries it.
    openAi: { maxTokensField: 'max_tokens', includeUsageOption: false },
  },
  xai: {
    id: 'xai',
    name: 'xAI',
    protocol: 'openai-compatible',
    docsUrl: 'https://docs.grok.com/developers/rest-api-reference/inference/chat-completions',
    authHeaders: bearer,
    verifyUrl: 'https://api.x.ai/v1/models',
    modelsUrl: 'https://api.x.ai/v1/models',
    modelsShape: 'data-ids',
    chatUrl: () => 'https://api.x.ai/v1/chat/completions',
    openAi: { maxTokensField: 'max_tokens', includeUsageOption: true },
  },
  deepseek: {
    id: 'deepseek',
    name: 'DeepSeek',
    protocol: 'openai-compatible',
    docsUrl: 'https://api-docs.deepseek.com/api/create-chat-completion',
    authHeaders: bearer,
    verifyUrl: 'https://api.deepseek.com/models',
    modelsUrl: 'https://api.deepseek.com/models',
    modelsShape: 'data-ids',
    chatUrl: () => 'https://api.deepseek.com/chat/completions',
    openAi: { maxTokensField: 'max_tokens', includeUsageOption: true },
  },
  cohere: {
    id: 'cohere',
    name: 'Cohere',
    protocol: 'cohere',
    docsUrl: 'https://docs.cohere.com/reference/chat-stream',
    authHeaders: bearer,
    verifyUrl: 'https://api.cohere.com/v1/models?page_size=1',
    modelsUrl: 'https://api.cohere.com/v1/models?page_size=1000&endpoint=chat',
    modelsShape: 'cohere',
    chatUrl: () => 'https://api.cohere.com/v2/chat',
  },
  groq: {
    id: 'groq',
    name: 'Groq',
    protocol: 'openai-compatible',
    docsUrl: 'https://console.groq.com/docs/api-reference',
    authHeaders: bearer,
    verifyUrl: 'https://api.groq.com/openai/v1/models',
    modelsUrl: 'https://api.groq.com/openai/v1/models',
    modelsShape: 'data-ids',
    chatUrl: () => 'https://api.groq.com/openai/v1/chat/completions',
    openAi: { maxTokensField: 'max_completion_tokens', includeUsageOption: true },
  },
  together: {
    id: 'together',
    name: 'Together AI',
    protocol: 'openai-compatible',
    docsUrl: 'https://docs.together.ai/reference/chat-completions',
    authHeaders: bearer,
    verifyUrl: 'https://api.together.ai/v1/models',
    modelsUrl: 'https://api.together.ai/v1/models',
    modelsShape: 'data-ids',
    chatUrl: () => 'https://api.together.ai/v1/chat/completions',
    // stream_options is not in Together's spec: not sent.
    openAi: { maxTokensField: 'max_tokens', includeUsageOption: false },
  },
  openrouter: {
    id: 'openrouter',
    name: 'OpenRouter',
    protocol: 'openai-compatible',
    docsUrl: 'https://openrouter.ai/docs/api/reference/authentication',
    authHeaders: bearer,
    // The models list is public, so it cannot prove a key works: the
    // "current key" endpoint answers 401 without a valid key.
    verifyUrl: 'https://openrouter.ai/api/v1/key',
    modelsUrl: 'https://openrouter.ai/api/v1/models',
    modelsShape: 'data-ids',
    chatUrl: () => 'https://openrouter.ai/api/v1/chat/completions',
    // OpenRouter always sends usage in a final chunk (the opt-in is deprecated).
    openAi: { maxTokensField: 'max_tokens', includeUsageOption: false },
  },
}

export function isProviderId(value: string): value is ProviderId {
  return (PROVIDER_IDS as readonly string[]).includes(value)
}

/** Reads the model ids out of a models list answer; unknown shapes give []. */
export function parseModelIds(shape: ModelsListShape, body: unknown): string[] {
  const asRecord = (value: unknown): Record<string, unknown> =>
    value && typeof value === 'object' ? (value as Record<string, unknown>) : {}
  const list = (value: unknown): unknown[] => (Array.isArray(value) ? value : [])
  const strings = (values: unknown[]): string[] =>
    values.filter((value): value is string => typeof value === 'string' && value.length > 0)

  switch (shape) {
    case 'data-ids': {
      const models = Array.isArray(body) ? body : list(asRecord(body).data)
      return strings(models.map((model) => asRecord(model).id))
    }
    case 'gemini':
      return strings(
        list(asRecord(body).models)
          .map(asRecord)
          // Only models that can chat; names come as "models/<id>".
          .filter((model) =>
            list(model.supportedGenerationMethods).includes('streamGenerateContent'),
          )
          .map((model) => String(model.name ?? '').replace(/^models\//, '')),
      )
    case 'cohere':
      return strings(
        list(asRecord(body).models)
          .map(asRecord)
          .filter((model) => list(model.endpoints).includes('chat'))
          .map((model) => model.name),
      )
  }
}
