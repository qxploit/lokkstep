// Per-dialect request building and stream normalization.
//
// Each provider streams in its own format. normalizeProviderStream turns
// every one of them into the same small set of events, which the BYO chat
// service relays as the gateway's existing SSE events (thinking, delta,
// done, error), so the app needs no provider-specific code:
//
//   anthropic          named SSE events: message_start, content_block_*, message_delta...
//   openai-compatible  `data:` JSON chunks with choices[0].delta, ended by `data: [DONE]`
//                      (OpenAI, Mistral, xAI, DeepSeek, Groq, Together, OpenRouter)
//   gemini             `data:` JSON GenerateContentResponse chunks (alt=sse)
//   cohere             `data:` JSON chat v2 events typed content-delta, message-end...
import type { ProviderDefinition } from './provider-registry.js'
import type { RawSseEvent } from './sse-parser.js'

/** One message of the conversation, as the gateway accepts it. */
export type ConversationMessage = { role: 'user' | 'assistant'; content: string }

/** What a provider stream is reduced to. */
export type NormalizedStreamEvent =
  /** The model started reasoning (its text is not shown). */
  | { type: 'thinking' }
  /** Next piece of the answer. */
  | { type: 'delta'; text: string }
  /** Token counts; a later event overrides the fields it carries. */
  | { type: 'usage'; inputTokens?: number; outputTokens?: number }
  /** Why the reply ended, in the provider's own words (end_turn, stop, STOP...). */
  | { type: 'stop'; reason: string }
  /** The model that actually answered, when the provider says. */
  | { type: 'model'; model: string }
  /** The provider reported a failure in the middle of the stream. */
  | { type: 'error'; message: string }

/** A ready-to-send HTTP request (the key is only inside `headers`). */
export type ProviderRequest = { url: string; headers: Record<string, string>; body: string }

export function buildChatRequest(
  provider: ProviderDefinition,
  apiKey: string,
  params: {
    model: string
    messages: ConversationMessage[]
    system: string | undefined
    maxOutputTokens: number
  },
): ProviderRequest {
  const headers = {
    ...provider.authHeaders(apiKey),
    'Content-Type': 'application/json',
    Accept: 'text/event-stream',
  }
  const system = params.system?.trim() || undefined
  let body: Record<string, unknown>

  switch (provider.protocol) {
    case 'anthropic':
      body = {
        model: params.model,
        max_tokens: params.maxOutputTokens,
        stream: true,
        ...(system ? { system } : {}),
        messages: params.messages,
      }
      break
    case 'openai-compatible': {
      const options = provider.openAi ?? {
        maxTokensField: 'max_tokens',
        includeUsageOption: false,
      }
      body = {
        model: params.model,
        stream: true,
        [options.maxTokensField]: params.maxOutputTokens,
        ...(options.includeUsageOption ? { stream_options: { include_usage: true } } : {}),
        messages: [...(system ? [{ role: 'system', content: system }] : []), ...params.messages],
      }
      break
    }
    case 'gemini':
      body = {
        // Gemini calls the assistant role "model".
        contents: params.messages.map((message) => ({
          role: message.role === 'assistant' ? 'model' : 'user',
          parts: [{ text: message.content }],
        })),
        ...(system ? { systemInstruction: { parts: [{ text: system }] } } : {}),
        generationConfig: { maxOutputTokens: params.maxOutputTokens },
      }
      break
    case 'cohere':
      body = {
        model: params.model,
        stream: true,
        max_tokens: params.maxOutputTokens,
        messages: [...(system ? [{ role: 'system', content: system }] : []), ...params.messages],
      }
      break
  }
  return { url: provider.chatUrl(params.model), headers, body: JSON.stringify(body) }
}

type Json = Record<string, unknown>
const asRecord = (value: unknown): Json =>
  value && typeof value === 'object' && !Array.isArray(value) ? (value as Json) : {}
const asNumber = (value: unknown): number | undefined =>
  typeof value === 'number' && Number.isFinite(value) ? value : undefined
const asString = (value: unknown): string | undefined =>
  typeof value === 'string' && value.length > 0 ? value : undefined

/** Parses a JSON event payload; a malformed one is skipped, not fatal. */
function parseJson(data: string): Json | null {
  try {
    return asRecord(JSON.parse(data))
  } catch {
    return null
  }
}

/** Message of an `{ error: { message } }` or `{ message }` payload. */
function errorMessage(value: unknown): string {
  const error = asRecord(value)
  return asString(error.message) ?? 'The provider reported an error.'
}

function* normalizeAnthropic(event: RawSseEvent, json: Json): Generator<NormalizedStreamEvent> {
  switch (event.event ?? json.type) {
    case 'message_start': {
      const message = asRecord(json.message)
      const usage = asRecord(message.usage)
      const model = asString(message.model)
      if (model) yield { type: 'model', model }
      // Cache reads and writes are input the key owner pays for too.
      const input =
        (asNumber(usage.input_tokens) ?? 0) +
        (asNumber(usage.cache_creation_input_tokens) ?? 0) +
        (asNumber(usage.cache_read_input_tokens) ?? 0)
      yield { type: 'usage', inputTokens: input, outputTokens: asNumber(usage.output_tokens) }
      break
    }
    case 'content_block_start':
      if (asRecord(json.content_block).type === 'thinking') yield { type: 'thinking' }
      break
    case 'content_block_delta': {
      const delta = asRecord(json.delta)
      const text = asString(delta.text)
      if (delta.type === 'text_delta' && text) yield { type: 'delta', text }
      break
    }
    case 'message_delta': {
      const reason = asString(asRecord(json.delta).stop_reason)
      if (reason) yield { type: 'stop', reason }
      // output_tokens here is cumulative for the whole reply.
      const output = asNumber(asRecord(json.usage).output_tokens)
      if (output !== undefined) yield { type: 'usage', outputTokens: output }
      break
    }
    case 'error':
      yield { type: 'error', message: errorMessage(json.error) }
      break
    default:
      // ping, content_block_stop, message_stop: nothing to relay.
      break
  }
}

function* normalizeOpenAiCompatible(json: Json): Generator<NormalizedStreamEvent> {
  // OpenRouter reports a failure after the 200 as a chunk with a top-level error.
  if (json.error) {
    yield { type: 'error', message: errorMessage(json.error) }
    return
  }
  const model = asString(json.model)
  if (model) yield { type: 'model', model }

  const choices = Array.isArray(json.choices) ? json.choices : []
  const choice = asRecord(choices[0])
  const delta = asRecord(choice.delta)
  // Reasoning models stream their reasoning in a separate field
  // (reasoning_content on DeepSeek, reasoning on OpenRouter and Groq).
  if (asString(delta.reasoning_content) || asString(delta.reasoning)) yield { type: 'thinking' }
  const text = asString(delta.content)
  if (text) yield { type: 'delta', text }
  const reason = asString(choice.finish_reason)
  if (reason) yield { type: 'stop', reason }

  // Usage may come on its own final chunk (choices: []), on the last content
  // chunk (DeepSeek), or under x_groq (Groq): read it wherever it is.
  const usage = asRecord(json.usage ?? asRecord(json.x_groq).usage)
  const input = asNumber(usage.prompt_tokens)
  const output = asNumber(usage.completion_tokens)
  if (input !== undefined || output !== undefined) {
    yield { type: 'usage', inputTokens: input, outputTokens: output }
  }
}

function* normalizeGemini(json: Json): Generator<NormalizedStreamEvent> {
  if (json.error) {
    yield { type: 'error', message: errorMessage(json.error) }
    return
  }
  const model = asString(json.modelVersion)
  if (model) yield { type: 'model', model }
  const candidate = asRecord(Array.isArray(json.candidates) ? json.candidates[0] : undefined)
  const parts = Array.isArray(asRecord(candidate.content).parts)
    ? (asRecord(candidate.content).parts as unknown[])
    : []
  for (const part of parts.map(asRecord)) {
    // Parts flagged `thought` are the model's reasoning summary: not shown.
    if (part.thought === true) {
      yield { type: 'thinking' }
      continue
    }
    const text = asString(part.text)
    if (text) yield { type: 'delta', text }
  }
  const reason = asString(candidate.finishReason)
  if (reason) yield { type: 'stop', reason }

  const usage = asRecord(json.usageMetadata)
  const input = asNumber(usage.promptTokenCount)
  const answer = asNumber(usage.candidatesTokenCount)
  const thoughts = asNumber(usage.thoughtsTokenCount)
  if (input !== undefined || answer !== undefined) {
    // Thinking tokens are billed as output.
    yield {
      type: 'usage',
      inputTokens: input,
      outputTokens:
        answer === undefined && thoughts === undefined
          ? undefined
          : (answer ?? 0) + (thoughts ?? 0),
    }
  }
}

function* normalizeCohere(json: Json): Generator<NormalizedStreamEvent> {
  const delta = asRecord(json.delta)
  switch (json.type) {
    case 'message-start': {
      const model = asString(json.model)
      if (model) yield { type: 'model', model }
      break
    }
    case 'content-delta': {
      const content = asRecord(asRecord(delta.message).content)
      const text = asString(content.text)
      if (text) yield { type: 'delta', text }
      if (asString(content.thinking)) yield { type: 'thinking' }
      break
    }
    case 'message-end': {
      const reason = asString(delta.finish_reason)
      if (reason) yield { type: 'stop', reason }
      // `tokens` is what the model processed; billed_units what Cohere bills.
      const usage = asRecord(delta.usage)
      const counts = Object.keys(asRecord(usage.billed_units)).length
        ? asRecord(usage.billed_units)
        : asRecord(usage.tokens)
      yield {
        type: 'usage',
        inputTokens: asNumber(counts.input_tokens),
        outputTokens: asNumber(counts.output_tokens),
      }
      if (reason === 'ERROR' || reason === 'TIMEOUT') {
        yield { type: 'error', message: `The provider ended the reply early (${reason}).` }
      }
      break
    }
    default:
      break
  }
}

/** Turns one raw SSE event of a provider into normalized events. */
export function* normalizeProviderEvent(
  protocol: ProviderDefinition['protocol'],
  event: RawSseEvent,
): Generator<NormalizedStreamEvent> {
  if (event.data === '[DONE]') return
  const json = parseJson(event.data)
  if (!json) return
  switch (protocol) {
    case 'anthropic':
      yield* normalizeAnthropic(event, json)
      break
    case 'openai-compatible':
      yield* normalizeOpenAiCompatible(json)
      break
    case 'gemini':
      yield* normalizeGemini(json)
      break
    case 'cohere':
      yield* normalizeCohere(json)
      break
  }
}

/** Normalizes a whole stream of raw SSE events. */
export async function* normalizeProviderStream(
  protocol: ProviderDefinition['protocol'],
  events: AsyncIterable<RawSseEvent>,
): AsyncGenerator<NormalizedStreamEvent> {
  for await (const event of events) yield* normalizeProviderEvent(protocol, event)
}
