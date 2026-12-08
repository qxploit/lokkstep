// Creates the Anthropic SDK client used by the AI module, or null when no
// ANTHROPIC_API_KEY is set (the assistant is then switched off: 503).
//
// The key is passed explicitly instead of letting the SDK look for other
// credentials (ANTHROPIC_AUTH_TOKEN, a developer's `ant auth login`
// profile...): on a server the gateway must use the key it was configured
// with, or nothing at all.
import Anthropic from '@anthropic-ai/sdk'
import type { AiConfig } from '../config/ai.config.js'

/** Injection token of the Anthropic client (null when AI is not configured). */
export const ANTHROPIC_CLIENT = Symbol('ANTHROPIC_CLIENT')

/**
 * Retries the SDK does on its own, with exponential backoff, for the
 * failures where a retry can help (connection errors, 408, 409, 429, 5xx
 * and 529 overloaded), honouring the API's retry-after header. This is the
 * SDK's default; it is written out so nobody adds a second retry loop.
 * Retries only happen before the first byte of a reply: a stream that
 * already started is never replayed.
 */
const MAX_RETRIES = 2
/**
 * Request timeout. Streaming replies send events continuously, so this only
 * bounds how long the gateway waits for a reply to start or keep going.
 */
const REQUEST_TIMEOUT_MS = 10 * 60 * 1000

export function createAnthropicClient(config: AiConfig): Anthropic | null {
  if (!config.anthropicApiKey) return null
  return new Anthropic({
    apiKey: config.anthropicApiKey,
    // Explicitly no bearer token, so a stray ANTHROPIC_AUTH_TOKEN in the
    // server environment cannot be picked up next to the key.
    authToken: null,
    maxRetries: MAX_RETRIES,
    timeout: REQUEST_TIMEOUT_MS,
  })
}
