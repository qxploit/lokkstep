// Names and options of every cookie the authentication front sets.
// All of them are httpOnly so page scripts can never read them.

/** Holds the access token once the user has signed in. */
export const SESSION_COOKIE = 'lokkstep_session'
/** Holds the OAuth `state` between /signin and /callback. */
export const STATE_COOKIE = 'lokkstep_oauth_state'
/** Holds the PKCE code verifier between /signin and /callback. */
export const VERIFIER_COOKIE = 'lokkstep_oauth_verifier'

/** How long a started sign-in may take before its cookies expire (seconds). */
export const SIGN_IN_ATTEMPT_MAX_AGE = 10 * 60
/** Fallback session length when FusionAuth does not send expires_in (seconds). */
export const DEFAULT_SESSION_MAX_AGE = 60 * 60

/**
 * Shared cookie options. `secure` follows the redirect URI scheme so cookies
 * work over plain http on localhost and are HTTPS-only in production.
 * SameSite=Lax lets the cookies ride along on FusionAuth's top-level
 * redirect back to /callback while still blocking cross-site POSTs.
 */
export function cookieOptions(redirectUri: string, maxAge: number) {
  return {
    httpOnly: true,
    secure: redirectUri.startsWith('https://'),
    sameSite: 'lax' as const,
    path: '/',
    maxAge,
  }
}
