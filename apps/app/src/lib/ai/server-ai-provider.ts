// AiProvider backed by the Lokkstep gateway (POST /ai/chat, Claude API).
//
// The request carries the httpOnly session cookie (credentials: 'include');
// the reply arrives as Server-Sent Events read from the fetch body. Aborting
// the signal closes the connection, and the gateway then cancels the
// upstream generation so it stops costing tokens.
import { GATEWAY_URL } from '../auth-config'
import { refreshSession } from '../session'
import {
  type AiChatRequest,
  type AiChatResult,
  type AiErrorKind,
  type AiProvider,
  AiProviderError,
  type AiQuota,
  type AiStreamHandlers,
} from './ai-provider'
import { readServerSentEvents } from './sse'

/** Body of the gateway's AI errors (HTTP body or SSE `error` event). */
type GatewayAiError = {
  statusCode?: number
  code?: string
  message?: string | string[]
  [key: string]: unknown
}

/** Maps an HTTP status + gateway error code to what the UI should show. */
function errorKindFor(status: number, code: string | undefined): AiErrorKind {
  if (status === 429 || code === 'ai_quota_exhausted') return 'quota_exhausted'
  if (code === 'ai_not_configured') return 'not_configured'
  if (status === 401) return 'sign_in_required'
  if (status === 400) return 'invalid_request'
  return 'unavailable'
}

/** Builds the error to throw from a gateway error body. */
function toProviderError(status: number, body: GatewayAiError | null): AiProviderError {
  const message = Array.isArray(body?.message) ? body.message.join(' ') : body?.message
  const kind = errorKindFor(status, body?.code)
  const fallbackMessage =
    kind === 'sign_in_required'
      ? 'Your session has ended. Reload the page to sign in again.'
      : `The assistant failed (HTTP ${status}).`
  return new AiProviderError(kind, message || fallbackMessage, body ?? {})
}

/** POST /ai/chat once. */
function postChat(request: AiChatRequest, signal: AbortSignal): Promise<Response> {
  return fetch(`${GATEWAY_URL}/ai/chat`, {
    method: 'POST',
    credentials: 'include',
    headers: { Accept: 'text/event-stream', 'Content-Type': 'application/json' },
    body: JSON.stringify(request),
    signal,
  })
}

/** GET /ai/usage: this month's usage and quota. */
export type AiMonthlyUsage = AiQuota & {
  periodStart: string
  requests: number
  costEstimateUsd: number
}

export async function fetchAiUsage(): Promise<AiMonthlyUsage> {
  const response = await fetch(`${GATEWAY_URL}/ai/usage`, {
    credentials: 'include',
    headers: { Accept: 'application/json' },
  })
  if (!response.ok) {
    const body = (await response.json().catch(() => null)) as GatewayAiError | null
    throw toProviderError(response.status, body)
  }
  return (await response.json()) as AiMonthlyUsage
}

export class ServerAiProvider implements AiProvider {
  readonly id = 'server'

  /** The gateway is only reachable online; whether AI is set up is known from its answers. */
  async isAvailable(): Promise<boolean> {
    return typeof navigator === 'undefined' || navigator.onLine
  }

  async streamChat(
    request: AiChatRequest,
    handlers: AiStreamHandlers,
    signal: AbortSignal,
  ): Promise<AiChatResult> {
    let response = await postChat(request, signal)
    // Expired access token: refresh the session once and try again.
    if (response.status === 401 && (await refreshSession())) {
      response = await postChat(request, signal)
    }
    if (!response.ok || !response.body) {
      const body = (await response.json().catch(() => null)) as GatewayAiError | null
      throw toProviderError(response.status, body)
    }

    for await (const serverEvent of readServerSentEvents(response.body)) {
      const data = JSON.parse(serverEvent.data) as Record<string, unknown>
      switch (serverEvent.event) {
        case 'thinking':
          handlers.onThinking?.()
          break
        case 'delta':
          handlers.onDelta(String(data.text ?? ''))
          break
        case 'done':
          return data as unknown as AiChatResult
        case 'error': {
          const body = data as GatewayAiError
          throw toProviderError(body.statusCode ?? 502, body)
        }
        default:
          // Unknown events are ignored so the gateway can add new ones.
          break
      }
    }
    // The connection closed without a `done` event (network drop).
    throw new AiProviderError('unavailable', 'The connection to the assistant was lost.')
  }
}
