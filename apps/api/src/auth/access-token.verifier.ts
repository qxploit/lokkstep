// Verifies FusionAuth access tokens and turns their claims into an
// AuthenticatedUser.
//
// The public keys come from an injected key resolver: in the running app it
// is jose's remote JWKS set (FusionAuth's /.well-known/jwks.json, fetched
// once and cached); in tests it is a local key set, so no network is used.
import { Inject, Injectable, Logger, ServiceUnavailableException } from '@nestjs/common'
import { errors, type JWTPayload, type JWTVerifyGetKey, jwtVerify } from 'jose'
import { type AuthConfig, authConfig } from '../config/auth.config.js'
import type { AuthenticatedUser } from './authenticated-user.js'

/** Injection token of the key resolver used to check token signatures. */
export const ACCESS_TOKEN_KEY_SET = Symbol('ACCESS_TOKEN_KEY_SET')

/**
 * Only RS256 is accepted: FusionAuth signs Lokkstep tokens with an RSA key
 * (see docker/fusionauth/kickstart.json). Pinning the algorithm blocks
 * "alg: none" and HMAC-with-public-key tricks.
 */
const ACCEPTED_ALGORITHMS = ['RS256']

/** Tolerated clock difference between FusionAuth and the gateway, in seconds. */
const CLOCK_TOLERANCE_SECONDS = 5

/** Why a token was refused. Safe to send to the client: no token content. */
export class InvalidAccessTokenError extends Error {
  constructor(readonly reason: 'expired' | 'invalid') {
    super(reason === 'expired' ? 'The access token has expired.' : 'The access token is invalid.')
    this.name = 'InvalidAccessTokenError'
  }
}

/** Keeps only the string entries of a claim that should be a string list. */
function readStringList(value: unknown): string[] {
  return Array.isArray(value)
    ? value.filter((entry): entry is string => typeof entry === 'string')
    : []
}

@Injectable()
export class AccessTokenVerifier {
  private readonly logger = new Logger(AccessTokenVerifier.name)

  constructor(
    @Inject(authConfig.KEY) private readonly config: AuthConfig,
    @Inject(ACCESS_TOKEN_KEY_SET) private readonly keySet: JWTVerifyGetKey,
  ) {}

  /**
   * Checks signature, issuer, audience (our client Id) and expiry, then
   * returns the user. Throws InvalidAccessTokenError for a bad token and a
   * 503 when the gateway itself is not configured to check tokens.
   */
  async verify(token: string): Promise<AuthenticatedUser> {
    if (!this.config.clientId) {
      // Without an audience any FusionAuth application's token would pass,
      // so refuse everything rather than guess.
      this.logger.error('FUSIONAUTH_CLIENT_ID is not set; every protected request is refused.')
      throw new ServiceUnavailableException('Authentication is not configured on this server.')
    }

    let payload: JWTPayload
    try {
      ;({ payload } = await jwtVerify(token, this.keySet, {
        issuer: this.config.issuer,
        audience: this.config.clientId,
        algorithms: ACCEPTED_ALGORITHMS,
        clockTolerance: CLOCK_TOLERANCE_SECONDS,
        // An access token without `exp` would never expire: refuse it.
        requiredClaims: ['exp', 'sub'],
      }))
    } catch (error) {
      if (error instanceof errors.JWTExpired) throw new InvalidAccessTokenError('expired')
      // The key set could not be downloaded or read: that is our problem
      // (FusionAuth down or misconfigured), not a bad token.
      if (error instanceof errors.JWKSTimeout || error instanceof errors.JWKSInvalid) {
        this.logger.error(`Cannot load FusionAuth signing keys: ${error.code}`)
        throw new ServiceUnavailableException('Authentication is temporarily unavailable.')
      }
      if (error instanceof errors.JOSEError) {
        // Log the jose error code (never the token) to diagnose refusals.
        this.logger.debug(`Access token refused: ${error.code}`)
        throw new InvalidAccessTokenError('invalid')
      }
      // Anything else (network failure while fetching keys...) is also a
      // server-side problem.
      this.logger.error('Access token verification failed unexpectedly', error)
      throw new ServiceUnavailableException('Authentication is temporarily unavailable.')
    }

    return {
      id: payload.sub as string,
      email: typeof payload.email === 'string' ? payload.email : null,
      roles: readStringList(payload.roles),
    }
  }
}
