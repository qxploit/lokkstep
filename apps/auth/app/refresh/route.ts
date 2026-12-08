// POST /refresh: renews the access token without a new sign-in.
//
// The web app calls it (fetch with credentials: 'include') when the gateway
// answers 401 because the access token expired. It reads the refresh token
// from its httpOnly cookie, asks FusionAuth for a new access token
// (refresh_token grant) and rewrites the session cookie. Answers 204 on
// success and 401 JSON when there is no usable refresh token, in which case
// the app sends the user to /signin.
//
// Browser calls come from the app's origin, so this route answers CORS for
// the origins in AUTH_ALLOWED_RETURN_ORIGINS only, with credentials. Calls
// from any other origin are refused before FusionAuth is contacted.
import { type NextRequest, NextResponse } from 'next/server'
import { REFRESH_COOKIE } from '@/lib/cookies'
import {
  readFusionAuthConfig,
  refreshAccessToken,
  TokenRequestRefusedError,
} from '@/lib/fusionauth'
import { isAllowedAppOrigin } from '@/lib/return-to'
import { clearSessionCookies, setSessionCookies } from '@/lib/session'

export const dynamic = 'force-dynamic'

/**
 * CORS headers for an allowed app origin. The exact origin is echoed (never
 * "*", which browsers reject together with credentials) and `Vary: Origin`
 * keeps caches from serving one origin's answer to another.
 */
function corsHeaders(origin: string | null): Record<string, string> {
  if (!isAllowedAppOrigin(origin)) return { Vary: 'Origin' }
  return {
    'Access-Control-Allow-Origin': origin,
    'Access-Control-Allow-Credentials': 'true',
    'Access-Control-Allow-Methods': 'POST, OPTIONS',
    'Access-Control-Allow-Headers': 'Content-Type',
    'Access-Control-Max-Age': '600',
    Vary: 'Origin',
  }
}

/** JSON error body in the same shape as the gateway's errors. */
function errorResponse(origin: string | null, status: number, message: string) {
  return NextResponse.json(
    { statusCode: status, error: status === 401 ? 'Unauthorized' : 'Forbidden', message },
    { status, headers: corsHeaders(origin) },
  )
}

/** Preflight. A plain fetch POST does not need one, but a JSON body would. */
export function OPTIONS(request: NextRequest) {
  return new NextResponse(null, {
    status: 204,
    headers: corsHeaders(request.headers.get('origin')),
  })
}

/** Rotates the access token from the refresh token cookie. */
export async function POST(request: NextRequest) {
  const origin = request.headers.get('origin')
  // Browsers always send Origin on POST. Accept this front's own pages and
  // the allowlisted apps; refuse everything else (CSRF protection on top of
  // SameSite=Lax, which does not cover sibling subdomains).
  if (origin !== null && origin !== request.nextUrl.origin && !isAllowedAppOrigin(origin)) {
    return errorResponse(origin, 403, 'Origin not allowed.')
  }

  const refreshToken = request.cookies.get(REFRESH_COOKIE)?.value
  if (!refreshToken) return errorResponse(origin, 401, 'Sign-in required: no refresh token.')

  let config: ReturnType<typeof readFusionAuthConfig>
  try {
    config = readFusionAuthConfig()
  } catch (error) {
    console.error(error)
    return NextResponse.json(
      { statusCode: 503, error: 'Service Unavailable', message: 'Sign-in is not configured.' },
      { status: 503, headers: corsHeaders(origin) },
    )
  }

  try {
    const tokens = await refreshAccessToken(config, refreshToken)
    const response = new NextResponse(null, { status: 204, headers: corsHeaders(origin) })
    setSessionCookies(response, config, tokens)
    return response
  } catch (error) {
    if (error instanceof TokenRequestRefusedError) {
      // Expired or revoked refresh token: drop both cookies so the app goes
      // straight to /signin instead of retrying with a dead token.
      const response = errorResponse(origin, 401, 'Sign-in required: the session has ended.')
      clearSessionCookies(response, config.redirectUri)
      return response
    }
    console.error(error)
    return NextResponse.json(
      { statusCode: 502, error: 'Bad Gateway', message: 'Could not reach the sign-in service.' },
      { status: 502, headers: corsHeaders(origin) },
    )
  }
}
