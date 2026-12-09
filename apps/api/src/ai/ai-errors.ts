// Turns failures of the Claude API into clear answers for Lokkstep clients.
//
// The same mapping is used twice: before the reply starts (the error becomes
// a normal HTTP error response) and after it started (the HTTP status is
// already 200, so the error is sent as an SSE `error` event instead).
// Messages never include the API key or the upstream request body.
import Anthropic from '@anthropic-ai/sdk'
import { HttpException, HttpStatus, type Logger } from '@nestjs/common'

/** Stable error codes clients can switch on (messages may change). */
export type AiErrorCode =
  | 'ai_not_configured'
  | 'ai_quota_exhausted'
  | 'ai_rate_limited'
  | 'ai_overloaded'
  | 'ai_invalid_request'
  | 'ai_misconfigured'
  | 'ai_unreachable'
  | 'ai_upstream_error'
  | 'ai_metering_unavailable'
  // Bring-your-own-key errors (src/ai/keys).
  | 'ai_keys_not_configured'
  | 'ai_key_not_found'
  | 'ai_key_forbidden'
  | 'ai_key_rejected'
  | 'ai_key_billing'
  | 'ai_key_verification_failed'

/** JSON body of every AI error, as HTTP body or SSE `error` event data. */
export type AiErrorBody = {
  statusCode: number
  code: AiErrorCode
  message: string
  /** Seconds to wait before retrying, when the API said so. */
  retryAfterSeconds?: number
}

/** Reads the retry-after header (seconds) of an API error, if any. */
function retryAfterSeconds(error: InstanceType<typeof Anthropic.APIError>): number | undefined {
  const value = error.headers?.get('retry-after')
  const seconds = value ? Number(value) : Number.NaN
  return Number.isFinite(seconds) && seconds >= 0 ? Math.ceil(seconds) : undefined
}

/**
 * Classifies an error thrown by the SDK (or by the stream) into the answer
 * the client gets, and logs what an operator needs to investigate.
 * Errors raised in the middle of a stream carry no HTTP status, only the
 * API error type, so both are checked.
 */
export function describeAnthropicError(error: unknown, logger: Logger): AiErrorBody {
  if (!(error instanceof Anthropic.APIError)) {
    logger.error(`AI request failed: ${(error as Error)?.name ?? 'unknown error'}`)
    return {
      statusCode: HttpStatus.BAD_GATEWAY,
      code: 'ai_upstream_error',
      message: 'The AI service failed. Try again.',
    }
  }
  // requestID identifies the call in the Claude Console logs; never the key.
  const reference = `status ${error.status ?? 'n/a'}, type ${error.type ?? 'n/a'}, request ${error.requestID ?? 'n/a'}`

  if (error instanceof Anthropic.APIConnectionError) {
    // Includes APIConnectionTimeoutError: the API could not be reached.
    logger.error(`Could not reach the Claude API (${error.name})`)
    return {
      statusCode: HttpStatus.BAD_GATEWAY,
      code: 'ai_unreachable',
      message: 'The AI service could not be reached. Try again in a moment.',
    }
  }
  if (error instanceof Anthropic.RateLimitError || error.type === 'rate_limit_error') {
    // The SDK already retried with backoff. This is Lokkstep's account limit
    // at Anthropic, not the user's quota, so it is a 503 (try later), never
    // a 429 that the app would show as "your quota is used up".
    logger.warn(`Claude API rate limit reached (${reference})`)
    return {
      statusCode: HttpStatus.SERVICE_UNAVAILABLE,
      code: 'ai_rate_limited',
      message: 'The assistant is receiving too many requests right now. Try again in a moment.',
      retryAfterSeconds: retryAfterSeconds(error),
    }
  }
  if (error instanceof Anthropic.OverloadedError || error.type === 'overloaded_error') {
    logger.warn(`Claude API overloaded (${reference})`)
    return {
      statusCode: HttpStatus.SERVICE_UNAVAILABLE,
      code: 'ai_overloaded',
      message: 'The AI service is temporarily overloaded. Try again in a moment.',
      retryAfterSeconds: retryAfterSeconds(error),
    }
  }
  if (
    error instanceof Anthropic.BadRequestError ||
    error instanceof Anthropic.ContentTooLargeError ||
    error.type === 'invalid_request_error'
  ) {
    // Usually a conversation that is too long, or content the API refuses.
    // The API's own explanation is safe to show and helps the user fix it.
    logger.warn(`Claude API refused the request (${reference}): ${error.apiMessage ?? ''}`)
    return {
      statusCode: HttpStatus.BAD_REQUEST,
      code: 'ai_invalid_request',
      message: error.apiMessage
        ? `The AI service refused this request: ${error.apiMessage}`
        : 'The AI service refused this request. Try a shorter conversation.',
    }
  }
  if (
    error instanceof Anthropic.AuthenticationError ||
    error instanceof Anthropic.PermissionDeniedError ||
    error instanceof Anthropic.NotFoundError ||
    error instanceof Anthropic.PaymentRequiredError ||
    error.type === 'authentication_error' ||
    error.type === 'permission_error' ||
    error.type === 'billing_error'
  ) {
    // A server-side setup problem (bad or revoked key, unknown model id,
    // no API credits): the user can do nothing about it.
    logger.error(`Claude API refused the gateway's credentials or settings (${reference})`)
    return {
      statusCode: HttpStatus.SERVICE_UNAVAILABLE,
      code: 'ai_misconfigured',
      message: 'The assistant is not set up correctly on this server. Please contact support.',
    }
  }
  logger.error(`Claude API error (${reference})`)
  return {
    statusCode: HttpStatus.BAD_GATEWAY,
    code: 'ai_upstream_error',
    message: 'The AI service failed. Try again.',
  }
}

/** Wraps an error body into the Nest exception that sends it as the HTTP answer. */
export function toHttpException(body: AiErrorBody): HttpException {
  return new HttpException(body, body.statusCode)
}
