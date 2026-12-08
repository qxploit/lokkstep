// Auth feature: verifies FusionAuth access tokens and exposes GET /me.
// Other modules protect their routes by importing this module and adding
// @UseGuards(SessionAuthGuard).
import { Module } from '@nestjs/common'
import { createRemoteJWKSet } from 'jose'
import { type AuthConfig, authConfig } from '../config/auth.config.js'
import { ACCESS_TOKEN_KEY_SET, AccessTokenVerifier } from './access-token.verifier.js'
import { MeController } from './me.controller.js'
import { SessionAuthGuard } from './session-auth.guard.js'

/** How long downloaded public keys stay cached (FusionAuth rarely rotates). */
const JWKS_CACHE_MAX_AGE_MS = 10 * 60 * 1000
/** Minimum time between two downloads triggered by an unknown key Id. */
const JWKS_COOLDOWN_MS = 30 * 1000

@Module({
  controllers: [MeController],
  providers: [
    {
      // One remote key set for the whole app, so the cache is shared. It is
      // lazy: nothing is downloaded until the first token is checked, so
      // the gateway starts even when FusionAuth is down.
      provide: ACCESS_TOKEN_KEY_SET,
      inject: [authConfig.KEY],
      useFactory: (config: AuthConfig) =>
        createRemoteJWKSet(new URL(config.jwksUrl), {
          cacheMaxAge: JWKS_CACHE_MAX_AGE_MS,
          cooldownDuration: JWKS_COOLDOWN_MS,
        }),
    },
    AccessTokenVerifier,
    SessionAuthGuard,
  ],
  exports: [AccessTokenVerifier, SessionAuthGuard],
})
export class AuthModule {}
