// The signed-in user as the gateway sees it, built from a verified access
// token, plus the minimal request shape the auth code reads and writes.
// No Express types are imported: the guard only needs headers and one slot.

/** Who made the request, taken from the claims of a verified access token. */
export type AuthenticatedUser = {
  /** FusionAuth user Id (the token's `sub` claim). */
  id: string
  /** E-mail address, or null when the token does not carry one. */
  email: string | null
  /** Roles of the user in the Lokkstep FusionAuth application. */
  roles: string[]
}

/** The parts of an HTTP request the session guard needs. */
export type RequestWithUser = {
  headers: Record<string, string | string[] | undefined>
  /** Set by SessionAuthGuard once the token is verified. */
  user?: AuthenticatedUser
}
