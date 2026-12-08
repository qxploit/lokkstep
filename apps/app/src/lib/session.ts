// Who is signed in, asked to the gateway.
//
// The session lives in an httpOnly cookie set by the authentication front,
// so this code never touches a token: it only sends requests with
// credentials: 'include' and lets the browser attach the cookie.
import { AUTH_URL, GATEWAY_URL } from './auth-config'

/** The signed-in user, as returned by the gateway's GET /me. */
export type SignedInUser = {
  id: string
  email: string | null
  roles: string[]
}

/** Thrown when no valid session exists and the user must sign in again. */
export class SignInRequiredError extends Error {
  constructor() {
    super('Sign-in required')
    this.name = 'SignInRequiredError'
  }
}

/** GET {gateway}/me with the session cookie. Returns null on 401. */
async function fetchMe(): Promise<SignedInUser | null> {
  const response = await fetch(`${GATEWAY_URL}/me`, {
    credentials: 'include',
    headers: { Accept: 'application/json' },
  })
  if (response.status === 401) return null
  if (!response.ok) throw new Error(`The gateway answered HTTP ${response.status} to GET /me`)
  return (await response.json()) as SignedInUser
}

/** POST {auth}/refresh: asks for a new access token. True when it worked. */
export async function refreshSession(): Promise<boolean> {
  try {
    const response = await fetch(`${AUTH_URL}/refresh`, { method: 'POST', credentials: 'include' })
    return response.ok
  } catch {
    // Auth front unreachable: treat like an ended session.
    return false
  }
}

/**
 * Returns the signed-in user. When the access token is missing or expired,
 * tries one refresh and asks again; if that still fails, throws
 * SignInRequiredError so the caller can send the user to the sign-in page.
 */
export async function fetchSignedInUser(): Promise<SignedInUser> {
  const user = await fetchMe()
  if (user) return user
  if (await refreshSession()) {
    const refreshedUser = await fetchMe()
    if (refreshedUser) return refreshedUser
  }
  throw new SignInRequiredError()
}
