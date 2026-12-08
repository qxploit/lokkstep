// PKCE (RFC 7636) and state helpers for the Authorization Code flow.
// Uses Node's crypto module, so it runs in the Node.js runtime only.
import { createHash, randomBytes, timingSafeEqual } from 'node:crypto'

/** Returns `byteLength` cryptographically random bytes as base64url text. */
function randomBase64Url(byteLength: number): string {
  return randomBytes(byteLength).toString('base64url')
}

/**
 * Creates a PKCE code verifier: 32 random bytes give a 43 character string,
 * the minimum length RFC 7636 allows, with 256 bits of entropy.
 */
export function createCodeVerifier(): string {
  return randomBase64Url(32)
}

/** Derives the S256 code challenge (base64url of SHA-256) from a verifier. */
export function createCodeChallenge(codeVerifier: string): string {
  return createHash('sha256').update(codeVerifier).digest('base64url')
}

/** Creates the opaque `state` value used to detect forged callbacks. */
export function createState(): string {
  return randomBase64Url(24)
}

/** Compares two secrets in constant time so timing does not leak them. */
export function secretsMatch(expected: string, received: string): boolean {
  const expectedBytes = Buffer.from(expected)
  const receivedBytes = Buffer.from(received)
  return (
    expectedBytes.length === receivedBytes.length && timingSafeEqual(expectedBytes, receivedBytes)
  )
}
