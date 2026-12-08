// Typed settings for verifying FusionAuth access tokens, read from the
// environment under the "auth" namespace (inject with @Inject(authConfig.KEY)).
//
// FusionAuth signs access tokens with an RSA key (RS256). The gateway never
// sees that private key: it downloads the public keys from FusionAuth's JWKS
// endpoint and checks the signature, the issuer, the audience and the expiry.
import { registerAs } from '@nestjs/config'

/** Local FusionAuth started by docker/docker-compose.yml (profile "auth"). */
const DEFAULT_FUSIONAUTH_URL = 'http://localhost:9011'

/** Parses a base URL and strips trailing slashes so paths can be appended. */
function parseBaseUrl(name: string, rawUrl: string | undefined, fallback: string): string {
  const value = rawUrl?.trim() || fallback
  try {
    return new URL(value).toString().replace(/\/+$/, '')
  } catch {
    throw new Error(`${name} must be an absolute URL, got "${value}"`)
  }
}

export const authConfig = registerAs('auth', () => {
  const fusionAuthUrl = parseBaseUrl(
    'FUSIONAUTH_URL',
    process.env.FUSIONAUTH_URL,
    DEFAULT_FUSIONAUTH_URL,
  )
  return {
    /** Base URL of FusionAuth, e.g. http://localhost:9011. */
    fusionAuthUrl,
    /** Where FusionAuth publishes its public signing keys. */
    jwksUrl: `${fusionAuthUrl}/.well-known/jwks.json`,
    /**
     * Expected `iss` claim: the tenant issuer configured in FusionAuth.
     * Defaults to FUSIONAUTH_URL, which is what the local kickstart sets.
     * Compared as an exact string, so it is not normalised.
     */
    issuer: process.env.FUSIONAUTH_ISSUER?.trim() || fusionAuthUrl,
    /**
     * Expected `aud` claim: the client Id of the Lokkstep FusionAuth
     * application. Empty means "not configured": protected routes then
     * refuse every request instead of accepting tokens for any audience.
     */
    clientId: process.env.FUSIONAUTH_CLIENT_ID?.trim() ?? '',
  }
})

/** Shape of the "auth" settings, for constructor injection. */
export type AuthConfig = ReturnType<typeof authConfig>
