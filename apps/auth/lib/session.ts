// Writing and clearing the session cookies on a response, in one place so
// /callback, /refresh and /signout always agree on names and options.
import type { NextResponse } from 'next/server'
import {
  cookieOptions,
  DEFAULT_SESSION_MAX_AGE,
  REFRESH_COOKIE,
  REFRESH_COOKIE_MAX_AGE,
  SESSION_COOKIE,
} from './cookies'
import type { FusionAuthConfig, TokenResponse } from './fusionauth'

/**
 * Stores the access token in the shared session cookie and, when FusionAuth
 * sent one, the refresh token in the host-only refresh cookie. A response
 * without a refresh token leaves the existing refresh cookie untouched.
 */
export function setSessionCookies(
  response: NextResponse,
  config: FusionAuthConfig,
  tokens: TokenResponse,
): void {
  response.cookies.set(
    SESSION_COOKIE,
    tokens.access_token,
    cookieOptions(config.redirectUri, tokens.expires_in ?? DEFAULT_SESSION_MAX_AGE, 'shared'),
  )
  if (tokens.refresh_token) {
    response.cookies.set(
      REFRESH_COOKIE,
      tokens.refresh_token,
      cookieOptions(config.redirectUri, REFRESH_COOKIE_MAX_AGE, 'host'),
    )
  }
}

/**
 * Expires both session cookies. A cookie is only removed when the domain
 * matches the one it was set with, so the same options are reused with
 * maxAge 0 instead of a plain delete.
 */
export function clearSessionCookies(response: NextResponse, redirectUri: string): void {
  response.cookies.set(SESSION_COOKIE, '', cookieOptions(redirectUri, 0, 'shared'))
  response.cookies.set(REFRESH_COOKIE, '', cookieOptions(redirectUri, 0, 'host'))
}
