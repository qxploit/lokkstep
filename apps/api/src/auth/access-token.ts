// Finding the access token in a request.
//
// Browsers send it in the httpOnly `lokkstep_session` cookie set by the
// authentication front (apps/auth). Desktop and mobile clients, which hold
// the token themselves, send `Authorization: Bearer <token>` instead.

/** Name of the cookie set by apps/auth after sign-in. Keep both in sync. */
export const SESSION_COOKIE = 'lokkstep_session'

/** Returns the first value of a header that Node may give as a list. */
function firstHeaderValue(value: string | string[] | undefined): string | undefined {
  return Array.isArray(value) ? value[0] : value
}

/** Reads the token of an `Authorization: Bearer <token>` header, if any. */
export function readBearerToken(authorizationHeader: string | undefined): string | undefined {
  if (!authorizationHeader) return undefined
  // The scheme is case-insensitive (RFC 9110); the token itself is not.
  const match = /^Bearer\s+(\S+)\s*$/i.exec(authorizationHeader)
  return match?.[1]
}

/**
 * Reads one cookie from a raw `Cookie` header ("a=1; b=2"). Parsed by hand
 * so the gateway does not need cookie middleware for a single value.
 */
export function readCookie(cookieHeader: string | undefined, name: string): string | undefined {
  if (!cookieHeader) return undefined
  for (const pair of cookieHeader.split(';')) {
    const separatorIndex = pair.indexOf('=')
    if (separatorIndex === -1) continue
    if (pair.slice(0, separatorIndex).trim() !== name) continue
    const rawValue = pair.slice(separatorIndex + 1).trim()
    try {
      return decodeURIComponent(rawValue)
    } catch {
      // A malformed percent-encoding cannot be a valid token anyway.
      return undefined
    }
  }
  return undefined
}

/**
 * Finds the access token of a request. The Authorization header wins over
 * the cookie: a client that sends a header chose that token explicitly.
 */
export function extractAccessToken(
  headers: Record<string, string | string[] | undefined>,
): string | undefined {
  return (
    readBearerToken(firstHeaderValue(headers.authorization)) ??
    readCookie(firstHeaderValue(headers.cookie), SESSION_COOKIE)
  )
}
