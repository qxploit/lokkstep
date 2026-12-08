// Server-side FusionAuth settings and URL builders.
//
// Every value is read from the environment at request time (not at build
// time), so the app builds without FusionAuth being configured or running.
// This module must only be imported from server code: it can see the
// optional client secret.
import 'server-only'

/** Settings needed to talk to FusionAuth's OAuth 2.0 endpoints. */
export type FusionAuthConfig = {
  /** Base URL of the FusionAuth instance, without a trailing slash. */
  baseUrl: string
  /** Id of the FusionAuth application this front signs users into. */
  clientId: string
  /** Optional secret for confidential clients; empty for PKCE-only clients. */
  clientSecret: string | undefined
  /** Where FusionAuth sends the browser back after sign-in (our /callback). */
  redirectUri: string
}

/** Thrown when a required environment variable is missing. */
export class FusionAuthNotConfiguredError extends Error {
  constructor(variableName: string) {
    super(`${variableName} is not set; the FusionAuth sign-in flow cannot start.`)
    this.name = 'FusionAuthNotConfiguredError'
  }
}

/**
 * Reads the FusionAuth settings from the environment.
 * FUSIONAUTH_URL falls back to the local development instance; the client
 * Id and redirect URI have no safe default and must be provided.
 */
export function readFusionAuthConfig(): FusionAuthConfig {
  const baseUrl = (process.env.FUSIONAUTH_URL ?? 'http://localhost:9011').replace(/\/+$/, '')
  const clientId = process.env.FUSIONAUTH_CLIENT_ID
  const redirectUri = process.env.FUSIONAUTH_REDIRECT_URI
  if (!clientId) throw new FusionAuthNotConfiguredError('FUSIONAUTH_CLIENT_ID')
  if (!redirectUri) throw new FusionAuthNotConfiguredError('FUSIONAUTH_REDIRECT_URI')
  return {
    baseUrl,
    clientId,
    clientSecret: process.env.FUSIONAUTH_CLIENT_SECRET || undefined,
    redirectUri,
  }
}

/**
 * Builds the FusionAuth /oauth2/authorize URL that starts the Authorization
 * Code flow. `state` protects against CSRF on the callback, and the PKCE
 * `codeChallenge` binds the returned code to the verifier we keep server-side.
 */
export function buildAuthorizeUrl(
  config: FusionAuthConfig,
  state: string,
  codeChallenge: string,
): URL {
  const url = new URL('/oauth2/authorize', config.baseUrl)
  url.search = new URLSearchParams({
    client_id: config.clientId,
    redirect_uri: config.redirectUri,
    response_type: 'code',
    // openid: get an id_token; offline_access: allow a refresh token later.
    scope: 'openid offline_access',
    state,
    code_challenge: codeChallenge,
    code_challenge_method: 'S256',
  }).toString()
  return url
}

/** The subset of the /oauth2/token response this app relies on. */
export type TokenResponse = {
  access_token: string
  expires_in?: number
  id_token?: string
  refresh_token?: string
  token_type: string
}

/** Thrown when FusionAuth refuses a token request (bad code, revoked refresh token...). */
export class TokenRequestRefusedError extends Error {
  constructor(
    readonly grantType: string,
    readonly httpStatus: number,
  ) {
    super(`FusionAuth refused the ${grantType} token request with HTTP ${httpStatus}`)
    this.name = 'TokenRequestRefusedError'
  }
}

/**
 * POSTs a grant to FusionAuth's /oauth2/token endpoint (form-encoded, as the
 * OAuth spec requires) and returns the tokens. Runs on the server only, so
 * the client secret (if any) never reaches the browser.
 */
async function requestTokens(
  config: FusionAuthConfig,
  grant: Record<string, string> & { grant_type: string },
): Promise<TokenResponse> {
  const body = new URLSearchParams({ ...grant, client_id: config.clientId })
  if (config.clientSecret) body.set('client_secret', config.clientSecret)

  const response = await fetch(new URL('/oauth2/token', config.baseUrl), {
    method: 'POST',
    headers: { 'Content-Type': 'application/x-www-form-urlencoded', Accept: 'application/json' },
    body,
    cache: 'no-store',
    // Fail fast instead of hanging the request when FusionAuth is down.
    signal: AbortSignal.timeout(10_000),
  })
  if (!response.ok) throw new TokenRequestRefusedError(grant.grant_type, response.status)
  const tokens = (await response.json()) as Partial<TokenResponse>
  if (typeof tokens.access_token !== 'string') {
    throw new Error('FusionAuth token response has no access_token')
  }
  return tokens as TokenResponse
}

/** Exchanges the authorization code from /callback (plus the PKCE verifier) for tokens. */
export function exchangeCodeForTokens(
  config: FusionAuthConfig,
  code: string,
  codeVerifier: string,
): Promise<TokenResponse> {
  return requestTokens(config, {
    grant_type: 'authorization_code',
    code,
    code_verifier: codeVerifier,
    redirect_uri: config.redirectUri,
  })
}

/**
 * Trades a refresh token for a new access token (refresh_token grant).
 * FusionAuth may also return a new refresh token, depending on the
 * application's refresh token usage policy; callers must store it if so.
 */
export function refreshAccessToken(
  config: FusionAuthConfig,
  refreshToken: string,
): Promise<TokenResponse> {
  return requestTokens(config, { grant_type: 'refresh_token', refresh_token: refreshToken })
}

/**
 * Builds the FusionAuth /oauth2/logout URL, which ends the FusionAuth SSO
 * session too. Without a post-logout redirect FusionAuth falls back to the
 * logout URL configured on the application.
 */
export function buildLogoutUrl(config: FusionAuthConfig): URL {
  const url = new URL('/oauth2/logout', config.baseUrl)
  url.searchParams.set('client_id', config.clientId)
  return url
}
