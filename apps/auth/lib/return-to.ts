// Where to send the user after sign-in, without becoming an open redirect.
//
// Apps send users to /signin?return_to=<their current URL>. Only URLs whose
// origin (scheme + host + port) is listed in AUTH_ALLOWED_RETURN_ORIGINS are
// accepted; anything else is ignored and the user lands on this front's home
// page. The same list says which origins may call /refresh from a browser.

/** Reads AUTH_ALLOWED_RETURN_ORIGINS ("a,b,c") as normalised origins. */
export function readAllowedAppOrigins(): Set<string> {
  const origins = new Set<string>()
  for (const entry of (process.env.AUTH_ALLOWED_RETURN_ORIGINS ?? '').split(',')) {
    const trimmed = entry.trim()
    if (!trimmed) continue
    try {
      // new URL().origin normalises case and drops default ports and paths.
      origins.add(new URL(trimmed).origin)
    } catch {
      console.warn(`Ignoring invalid origin in AUTH_ALLOWED_RETURN_ORIGINS: "${trimmed}"`)
    }
  }
  return origins
}

/** True when `origin` (an Origin header value) is one of the app origins. */
export function isAllowedAppOrigin(origin: string | null): origin is string {
  return origin !== null && readAllowedAppOrigins().has(origin)
}

/**
 * Returns `rawUrl` as a safe absolute URL to redirect to, or null when it is
 * missing, malformed, not http(s), or points outside the allowlist.
 */
export function validateReturnTo(rawUrl: string | null | undefined): string | null {
  if (!rawUrl) return null
  let url: URL
  try {
    // No base URL: relative and protocol-relative ("//evil.com") values throw.
    url = new URL(rawUrl)
  } catch {
    return null
  }
  if (url.protocol !== 'https:' && url.protocol !== 'http:') return null
  // Credentials in a URL ("https://user@host") are never legitimate here.
  if (url.username || url.password) return null
  return readAllowedAppOrigins().has(url.origin) ? url.toString() : null
}
