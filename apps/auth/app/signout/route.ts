// POST /signout: ends the session.
//
// It deletes the local session cookie, then sends the browser to
// FusionAuth's logout endpoint so the single sign-on session ends too.
// POST (not GET) so that a link or image on another site cannot sign the
// user out; SameSite=Lax cookies are not sent on cross-site POSTs.
import { type NextRequest, NextResponse } from 'next/server'
import { SESSION_COOKIE } from '@/lib/cookies'
import { buildLogoutUrl, readFusionAuthConfig } from '@/lib/fusionauth'

export const dynamic = 'force-dynamic'

/** Clears the session cookie and redirects to FusionAuth (or home). */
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
  response.cookies.delete(SESSION_COOKIE)
  return response
}
