// The contract every AI backend of the app implements, so the UI does not
// care where a reply comes from.
//
// Hybrid routing (coming): today there is one provider, ServerAiProvider,
// which streams replies from the Lokkstep gateway (Claude API, metered per
// plan). A LocalAiProvider will be added for the desktop app: it runs a
// model on the device through Tauri commands, works offline and costs no
// quota. A small router will then pick a provider per request, roughly:
//   1. the user's explicit choice (e.g. "on-device only" for private data);
//   2. otherwise local when it isAvailable() and the task suits a small
//      model (short chats, rewriting, summarising), server for the rest;
//   3. fall back to the other provider when the chosen one is unavailable
//      (offline -> local; no local model or a failure -> server).
// Both providers share these types, so the Assistant page stays unchanged.

/** One turn of the conversation, as sent to a provider. */
export type AiChatMessage = {
  role: 'user' | 'assistant'
  content: string
}

/** What the UI asks for. */
export type AiChatRequest = {
  messages: AiChatMessage[]
  /** default = most capable model, fast = quicker and cheaper. */
  tier?: 'default' | 'fast'
}

/** Token counts of one reply. */
export type AiTokenUsage = {
  inputTokens: number
  outputTokens: number
  cacheCreationInputTokens: number
  cacheReadInputTokens: number
  totalTokens: number
}

/** Monthly quota of the signed-in user (server provider only). */
export type AiQuota = {
  plan: 'free' | 'pro' | 'business' | 'max'
  quotaTokens: number
  usedTokens: number
  remainingTokens: number
  resetsAt: string
}

/** How a reply ended. */
export type AiChatResult = {
  /** end_turn, max_tokens, refusal... as reported by the model. */
  stopReason: string | null
  model: string
  usage: AiTokenUsage | null
  /** Updated quota after this reply, when the provider meters usage. */
  quota: AiQuota | null
}

/** Callbacks a provider calls while the reply streams in. */
export type AiStreamHandlers = {
  /** The model started thinking before answering. */
  onThinking?: () => void
  /** The next piece of the answer text. */
  onDelta: (text: string) => void
}

/** Why a reply could not be produced, so the UI can show the right state. */
export type AiErrorKind =
  /** The server has no AI key yet (HTTP 503 ai_not_configured). */
  | 'not_configured'
  /** The monthly quota is used up (HTTP 429). */
  | 'quota_exhausted'
  /** The session ended; the user must sign in again. */
  | 'sign_in_required'
  /** The request itself was refused (e.g. conversation too long). */
  | 'invalid_request'
  /** Temporary failure: busy, overloaded, unreachable. Retrying later may work. */
  | 'unavailable'

export class AiProviderError extends Error {
  readonly kind: AiErrorKind
  /** Extra data from the server (e.g. quota numbers on quota_exhausted). */
  readonly details: Record<string, unknown>

  constructor(kind: AiErrorKind, message: string, details: Record<string, unknown> = {}) {
    super(message)
    this.name = 'AiProviderError'
    this.kind = kind
    this.details = details
  }
}

export interface AiProvider {
  /** Stable identifier, e.g. "server" or "local". */
  readonly id: string
  /** Whether this provider can take a request right now (cheap check, no model call). */
  isAvailable(): Promise<boolean>
  /**
   * Streams one reply. Resolves when it ends; rejects with AiProviderError,
   * or with an AbortError DOMException when `signal` is aborted (stop button).
   */
  streamChat(
    request: AiChatRequest,
    handlers: AiStreamHandlers,
    signal: AbortSignal,
  ): Promise<AiChatResult>
}
