// GET /callback: FusionAuth redirects here after the user signs in.
//
// It checks the returned `state` against the cookie set by /signin, then
// exchanges the authorization code (plus the PKCE verifier) for tokens on
// the server, stores the access token in the httpOnly session cookie and the
// refresh token in a separate httpOnly cookie, then sends the browser back
// to the app page saved by /signin (re-checked against the allowlist) or to
// this front's home page. Page scripts never see the tokens or the secret.
import { type NextRequest, NextResponse } from 'next/server'
import { RETURN_TO_COOKIE, STATE_COOKIE, VERIFIER_COOKIE } from '@/lib/cookies'
import { exchangeCodeForTokens, readFusionAuthConfig } from '@/lib/fusionauth'
import { secretsMatch } from '@/lib/pkce'
import { validateReturnTo } from '@/lib/return-to'
import { setSessionCookies } from '@/lib/session'

export const dynamic = 'force-dynamic'

/** Sends the browser home with an error code and clears the sign-in cookies. */
function failSignIn(request: NextRequest, errorCode: string) {
  const response = NextResponse.redirect(new URL(`/?error=${errorCode}`, request.url))
  response.cookies.delete(STATE_COOKIE)
  response.cookies.delete(VERIFIER_COOKIE)
  response.cookies.delete(RETURN_TO_COOKIE)
  return response
}

/** Completes the sign-in started by /signin. */
export async function GET(request: NextRequest) {
  const params = request.nextUrl.searchParams

  // FusionAuth reports a refused or failed sign-in with an `error` parameter.
  // Log the OAuth error code and description (never tokens) so a failed
  // sign-in can be diagnosed from the server logs; the user only sees a
  // generic message.
  const oauthError = params.get('error')
  if (oauthError) {
    console.error('FusionAuth refused the sign-in', {
      error: oauthError,
      description: params.get('error_description'),
      reason: params.get('error_reason'),
    })
    return failSignIn(request, 'access_denied')
  }

  const code = params.get('code')
  const returnedState = params.get('state')
  const expectedState = request.cookies.get(STATE_COOKIE)?.value
  const codeVerifier = request.cookies.get(VERIFIER_COOKIE)?.value
  if (!code || !returnedState || !expectedState || !codeVerifier) {
    return failSignIn(request, 'invalid_callback')
  }
  // A state mismatch means this callback was not started by this browser.
  if (!secretsMatch(expectedState, returnedState)) return failSignIn(request, 'invalid_state')

  let config: ReturnType<typeof readFusionAuthConfig>
  try {
    config = readFusionAuthConfig()
  } catch (error) {
    console.error(error)
    return failSignIn(request, 'not_configured')
  }

  try {
    const tokens = await exchangeCodeForTokens(config, code, codeVerifier)
    // The cookie was validated by /signin; validate again so a cookie
    // written by anything else can never turn this into an open redirect.
    const returnTo = validateReturnTo(request.cookies.get(RETURN_TO_COOKIE)?.value)
    const response = NextResponse.redirect(returnTo ?? new URL('/', request.url))
    setSessionCookies(response, config, tokens)
    response.cookies.delete(STATE_COOKIE)
    response.cookies.delete(VERIFIER_COOKIE)
    response.cookies.delete(RETURN_TO_COOKIE)
    return response
  } catch (error) {
    console.error(error)
    return failSignIn(request, 'token_exchange_failed')
  }
}
