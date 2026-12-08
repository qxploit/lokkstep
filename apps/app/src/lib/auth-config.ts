// Where the sign-in pieces live, in one place.
//   Gateway (apps/api):         answers GET /me from the session cookie.
//   Authentication front (apps/auth): /signin, /refresh and /signout; it
//   sets the httpOnly session cookie, which this app never reads itself.

/** NestJS gateway base URL. Override with VITE_GATEWAY_URL. */
export const GATEWAY_URL: string = (
  import.meta.env.VITE_GATEWAY_URL ?? 'http://localhost:3000'
).replace(/\/+$/, '')

/** Authentication front base URL. Override with VITE_AUTH_URL. */
export const AUTH_URL: string = (import.meta.env.VITE_AUTH_URL ?? 'http://localhost:3002').replace(
  /\/+$/,
  '',
)

/** Sign-in page that brings the user back to `returnTo` afterwards. */
export function buildSignInUrl(returnTo: string): string {
  const url = new URL('/signin', AUTH_URL)
  url.searchParams.set('return_to', returnTo)
  return url.toString()
}

/** Target of the sign-out form (a POST, so a plain link cannot sign out). */
export const SIGN_OUT_URL = `${AUTH_URL}/signout`
