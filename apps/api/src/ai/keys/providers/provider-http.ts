// HTTP plumbing shared by key verification, model listing and BYO chats:
// the injectable fetch, and the mapping of provider failures to the
// gateway's AI error bodies.
//
// Provider error texts are only relayed for "bad request" answers (they help
// the user fix the conversation), always with the user's key redacted and
// cut to a short length: some providers echo part of a rejected key back.
import { HttpStatus } from '@nestjs/common'
import type { AiErrorBody } from '../../ai-errors.js'
import type { ProviderDefinition } from './provider-registry.js'

/** Injection token of the fetch used to call providers (mocked in tests). */
export const PROVIDER_FETCH = Symbol('PROVIDER_FETCH')
export type FetchFunction = typeof fetch

/** Longest provider error text relayed to the client. */
const MAX_RELAYED_MESSAGE_CHARACTERS = 300

/** Replaces every occurrence of the key (and its long fragments) in a text. */
export function redactSecret(text: string, apiKey: string): string {
  if (!apiKey) return text
  let redacted = text.split(apiKey).join('[redacted]')
  // Also hide any 12+ character piece of the key (masked echoes like "sk-abc...xyz").
  for (let start = 0; start + 12 <= apiKey.length; start += 6) {
    redacted = redacted.split(apiKey.slice(start, start + 12)).join('[redacted]')
  }
  return redacted
}

/** Reads an error message out of a provider error body (JSON or text). */
function extractProviderMessage(bodyText: string): string | null {
  try {
    const json = JSON.parse(bodyText) as Record<string, unknown>
    const error = json.error
    if (typeof error === 'string') return error
    if (error && typeof error === 'object') {
      const message = (error as Record<string, unknown>).message
      if (typeof message === 'string') return message
    }
    if (typeof json.message === 'string') return json.message
    if (typeof json.detail === 'string') return json.detail
  } catch {
    // Not JSON: fall through to the raw text.
  }
  return bodyText.trim() || null
}

function retryAfterSeconds(headers: Headers): number | undefined {
  const value = headers.get('retry-after')
  const seconds = value ? Number(value) : Number.NaN
  return Number.isFinite(seconds) && seconds >= 0 ? Math.ceil(seconds) : undefined
}

/**
 * Maps a non-2xx provider answer to the error the client gets. Rate limits
 * become 503 (try later), never 429: in the app, 429 means "your Lokkstep
 * quota is used up", which a BYO call never touches.
 */
export function describeProviderHttpError(
  provider: ProviderDefinition,
  status: number,
  headers: Headers,
  bodyText: string,
  apiKey: string,
): AiErrorBody {
  if (status === 401 || status === 403) {
    return {
      statusCode: HttpStatus.BAD_REQUEST,
      code: 'ai_key_rejected',
      message: `${provider.name} rejected this API key (invalid, revoked, or missing permissions).`,
    }
  }
  if (status === 402) {
    return {
      statusCode: HttpStatus.BAD_REQUEST,
      code: 'ai_key_billing',
      message: `The ${provider.name} account of this key has no credit left. Add credit with ${provider.name}.`,
    }
  }
  if (status === 429) {
    return {
      statusCode: HttpStatus.SERVICE_UNAVAILABLE,
      code: 'ai_rate_limited',
      message: `${provider.name} is rate limiting this key. Try again in a moment.`,
      retryAfterSeconds: retryAfterSeconds(headers),
    }
  }
  if (status === 400 || status === 404 || status === 413 || status === 422) {
    const detail = extractProviderMessage(bodyText)
    const safeDetail = detail
      ? redactSecret(detail, apiKey).slice(0, MAX_RELAYED_MESSAGE_CHARACTERS)
      : null
    return {
      statusCode: HttpStatus.BAD_REQUEST,
      code: 'ai_invalid_request',
      message: safeDetail
        ? `${provider.name} refused this request: ${safeDetail}`
        : `${provider.name} refused this request. Check the model name.`,
    }
  }
  if (status === 503 || status === 529) {
    return {
      statusCode: HttpStatus.SERVICE_UNAVAILABLE,
      code: 'ai_overloaded',
      message: `${provider.name} is temporarily overloaded. Try again in a moment.`,
      retryAfterSeconds: retryAfterSeconds(headers),
    }
  }
  return {
    statusCode: HttpStatus.BAD_GATEWAY,
    code: 'ai_upstream_error',
    message: `${provider.name} failed (HTTP ${status}). Try again.`,
  }
}

/** Error body when the provider cannot be reached at all. */
export function providerUnreachable(provider: ProviderDefinition): AiErrorBody {
  return {
    statusCode: HttpStatus.BAD_GATEWAY,
    code: 'ai_unreachable',
    message: `${provider.name} could not be reached. Try again in a moment.`,
  }
}

/** Reads a response body as text without ever throwing. */
export async function readBodySafely(response: Response): Promise<string> {
  try {
    return await response.text()
  } catch {
    return ''
  }
}
