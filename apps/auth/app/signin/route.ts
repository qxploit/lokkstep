// GET /signin: starts the OAuth 2.0 Authorization Code + PKCE flow.
//
// It creates a fresh `state` and PKCE code verifier, stores both in
// short-lived httpOnly cookies, then redirects the browser to FusionAuth's
// authorize endpoint with only the derived code challenge.
import { type NextRequest, NextResponse } from 'next/server'
import {
  cookieOptions,
  SIGN_IN_ATTEMPT_MAX_AGE,
  STATE_COOKIE,
  VERIFIER_COOKIE,
} from '@/lib/cookies'
import { buildAuthorizeUrl, readFusionAuthConfig } from '@/lib/fusionauth'
import { createCodeChallenge, createCodeVerifier, createState } from '@/lib/pkce'

// Every request needs new random values, so this route is never cached.
export const dynamic = 'force-dynamic'

/** Redirects the browser to FusionAuth, or back home with an error code. */
export function GET(request: NextRequest) {
  let config: ReturnType<typeof readFusionAuthConfig>
  try {
    config = readFusionAuthConfig()
  } catch (error) {
    console.error(error)
    return NextResponse.redirect(new URL('/?error=not_configured', request.url))
  }

  const state = createState()
  const codeVerifier = createCodeVerifier()
  const response = NextResponse.redirect(
    buildAuthorizeUrl(config, state, createCodeChallenge(codeVerifier)),
  )

  const options = cookieOptions(config.redirectUri, SIGN_IN_ATTEMPT_MAX_AGE)
  response.cookies.set(STATE_COOKIE, state, options)
  response.cookies.set(VERIFIER_COOKIE, codeVerifier, options)
  return response
}
