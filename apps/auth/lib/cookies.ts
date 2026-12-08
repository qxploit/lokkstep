// Names and options of every cookie the authentication front sets.
// All of them are httpOnly so page scripts can never read them.

/**
 * Holds the access token once the user has signed in. It is the only cookie
 * other Lokkstep services read: the gateway (apps/api) verifies it on every
 * request. Shared with sibling subdomains when AUTH_COOKIE_DOMAIN is set.
 */
export const SESSION_COOKIE = 'lokkstep_session'
/**
 * Holds the refresh token. Only this front reads it (in /refresh), so it is
 * never shared with other subdomains: the gateway and the app never see it.
 */
export const REFRESH_COOKIE = 'lokkstep_refresh'
/** Holds the OAuth `state` between /signin and /callback. */
export const STATE_COOKIE = 'lokkstep_oauth_state'
/** Holds the PKCE code verifier between /signin and /callback. */
export const VERIFIER_COOKIE = 'lokkstep_oauth_verifier'
/** Holds the validated app URL to go back to after /callback. */
export const RETURN_TO_COOKIE = 'lokkstep_return_to'

/** How long a started sign-in may take before its cookies expire (seconds). */
export const SIGN_IN_ATTEMPT_MAX_AGE = 10 * 60
/** Fallback session length when FusionAuth does not send expires_in (seconds). */
export const DEFAULT_SESSION_MAX_AGE = 60 * 60
/**
 * Lifetime of the refresh token cookie (seconds): 30 days, the refresh token
 * lifetime set on the Lokkstep application in docker/fusionauth/kickstart.json.
 * FusionAuth stays the authority: an expired token is refused by /refresh.
 */
export const REFRESH_COOKIE_MAX_AGE = 30 * 24 * 60 * 60

/** Where a cookie may be sent. */
export type CookieScope =
  /** Only this host (the default for everything but the session cookie). */
  | 'host'
  /** Also the sibling subdomains named by AUTH_COOKIE_DOMAIN, if set. */
  | 'shared'

/**
 * Parent domain for the shared session cookie, e.g. ".lokkstep.com" so that
 * app.lokkstep.com and the gateway receive the cookie set by
 * authentication.lokkstep.com. Unset locally: cookies on `localhost` are
 * already sent to every port.
 */
function sharedCookieDomain(): string | undefined {
  return process.env.AUTH_COOKIE_DOMAIN?.trim() || undefined
}

/**
 * Shared cookie options. `secure` follows the redirect URI scheme so cookies
 * work over plain http on localhost and are HTTPS-only in production.
 * SameSite=Lax lets the cookies ride along on FusionAuth's top-level
 * redirect back to /callback while still blocking cross-site POSTs.
 */
export function cookieOptions(redirectUri: string, maxAge: number, scope: CookieScope = 'host') {
  return {
    httpOnly: true,
    secure: redirectUri.startsWith('https://'),
    sameSite: 'lax' as const,
    path: '/',
    maxAge,
    domain: scope === 'shared' ? sharedCookieDomain() : undefined,
  }
}
