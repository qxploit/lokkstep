// POST /signout: ends the session.
//
// It expires the session and refresh token cookies, then sends the browser
// to FusionAuth's logout endpoint so the single sign-on session ends too.
// POST (not GET) so that a link or image on another site cannot sign the
// user out; SameSite=Lax cookies are not sent on cross-site POSTs.
// The app (another origin) signs out by submitting a plain HTML form here.
import { type NextRequest, NextResponse } from 'next/server'
import { buildLogoutUrl, readFusionAuthConfig } from '@/lib/fusionauth'
import { clearSessionCookies } from '@/lib/session'

export const dynamic = 'force-dynamic'

/** Clears the session cookies and redirects to FusionAuth (or home). */
export function POST(request: NextRequest) {
  let destination: URL
  try {
    destination = buildLogoutUrl(readFusionAuthConfig())
  } catch {
    // Without FusionAuth settings, a local sign-out is all we can do.
    destination = new URL('/', request.url)
  }
  // 303 turns the POST into a GET on the next hop, as a browser expects.
  const response = NextResponse.redirect(destination, 303)
  // The redirect URI decides the `secure` flag the cookies were set with;
  // fall back to this request's own URL when it is not configured.
  clearSessionCookies(response, process.env.FUSIONAUTH_REDIRECT_URI ?? request.url)
  return response
}
