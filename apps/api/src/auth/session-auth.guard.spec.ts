// Unit tests for SessionAuthGuard and AccessTokenVerifier.
//
// A throwaway RSA key pair is generated per run; its public half is served
// through a local JWKS (createLocalJWKSet) in place of FusionAuth's remote
// key set, so the real verification code runs without any network call.
import { type ExecutionContext, UnauthorizedException } from '@nestjs/common'
import { Test } from '@nestjs/testing'
import {
  createLocalJWKSet,
  exportJWK,
  generateKeyPair,
  type JWTPayload,
  type KeyObject,
  SignJWT,
} from 'jose'
import { type AuthConfig, authConfig } from '../config/auth.config.js'
import { SESSION_COOKIE } from './access-token.js'
import { ACCESS_TOKEN_KEY_SET, AccessTokenVerifier } from './access-token.verifier.js'
import type { RequestWithUser } from './authenticated-user.js'
import { SessionAuthGuard } from './session-auth.guard.js'

const TEST_CONFIG: AuthConfig = {
  fusionAuthUrl: 'http://fusionauth.test',
  jwksUrl: 'http://fusionauth.test/.well-known/jwks.json',
  issuer: 'http://fusionauth.test',
  clientId: 'lokkstep-test-client',
}
const TEST_KEY_ID = 'test-signing-key'
const TEST_USER_ID = '00000000-0000-0000-0000-00000000abcd'

/** Builds an ExecutionContext around a fake HTTP request. */
function httpContext(request: RequestWithUser): ExecutionContext {
  return {
    switchToHttp: () => ({ getRequest: () => request }),
  } as unknown as ExecutionContext
}

describe('SessionAuthGuard', () => {
  let guard: SessionAuthGuard
  let signingKey: KeyObject | CryptoKey
  let foreignSigningKey: KeyObject | CryptoKey

  /** Signs a FusionAuth-like access token; `overrides` change the claims. */
  async function signToken(
    overrides: { payload?: JWTPayload; audience?: string; expiresAt?: number } = {},
    key = signingKey,
  ): Promise<string> {
    const now = Math.floor(Date.now() / 1000)
    return new SignJWT({
      email: 'ada@lokkstep.test',
      roles: ['admin', 'user'],
      ...overrides.payload,
    })
      .setProtectedHeader({ alg: 'RS256', kid: TEST_KEY_ID, typ: 'JWT' })
      .setSubject(TEST_USER_ID)
      .setIssuer(TEST_CONFIG.issuer)
      .setAudience(overrides.audience ?? TEST_CONFIG.clientId)
      .setIssuedAt(now - 60)
      .setExpirationTime(overrides.expiresAt ?? now + 900)
      .sign(key)
  }

  beforeAll(async () => {
    const keyPair = await generateKeyPair('RS256')
    signingKey = keyPair.privateKey
    // Same key Id, different key: must fail the signature check.
    foreignSigningKey = (await generateKeyPair('RS256')).privateKey

    const publicJwk = { ...(await exportJWK(keyPair.publicKey)), kid: TEST_KEY_ID, alg: 'RS256' }
    const moduleRef = await Test.createTestingModule({
      providers: [
        { provide: authConfig.KEY, useValue: TEST_CONFIG },
        { provide: ACCESS_TOKEN_KEY_SET, useValue: createLocalJWKSet({ keys: [publicJwk] }) },
        AccessTokenVerifier,
        SessionAuthGuard,
      ],
    }).compile()
    guard = moduleRef.get(SessionAuthGuard)
  })

  it('accepts a valid token from the session cookie and sets the user', async () => {
    const request: RequestWithUser = {
      headers: { cookie: `theme=dark; ${SESSION_COOKIE}=${await signToken()}` },
    }
    await expect(guard.canActivate(httpContext(request))).resolves.toBe(true)
    expect(request.user).toEqual({
      id: TEST_USER_ID,
      email: 'ada@lokkstep.test',
      roles: ['admin', 'user'],
    })
  })

  it('accepts a valid token from an Authorization: Bearer header', async () => {
    const request: RequestWithUser = {
      headers: { authorization: `Bearer ${await signToken()}` },
    }
    await expect(guard.canActivate(httpContext(request))).resolves.toBe(true)
    expect(request.user?.id).toBe(TEST_USER_ID)
  })

  it('refuses a request without any token', async () => {
    const request: RequestWithUser = { headers: { cookie: 'theme=dark' } }
    await expect(guard.canActivate(httpContext(request))).rejects.toBeInstanceOf(
      UnauthorizedException,
    )
    expect(request.user).toBeUndefined()
  })

  it('refuses an expired token', async () => {
    const tenMinutesAgo = Math.floor(Date.now() / 1000) - 600
    const request: RequestWithUser = {
      headers: { authorization: `Bearer ${await signToken({ expiresAt: tenMinutesAgo })}` },
    }
    const failure = await guard.canActivate(httpContext(request)).catch((error: unknown) => error)
    expect(failure).toBeInstanceOf(UnauthorizedException)
    expect((failure as UnauthorizedException).message).toMatch(/expired/)
  })

  it('refuses a token issued for another application (wrong audience)', async () => {
    const request: RequestWithUser = {
      headers: { authorization: `Bearer ${await signToken({ audience: 'another-client' })}` },
    }
    await expect(guard.canActivate(httpContext(request))).rejects.toBeInstanceOf(
      UnauthorizedException,
    )
  })

  it('refuses a token signed with a key FusionAuth does not publish', async () => {
    const request: RequestWithUser = {
      headers: { authorization: `Bearer ${await signToken({}, foreignSigningKey)}` },
    }
    await expect(guard.canActivate(httpContext(request))).rejects.toBeInstanceOf(
      UnauthorizedException,
    )
  })

  it('refuses a malformed token', async () => {
    const request: RequestWithUser = { headers: { authorization: 'Bearer not-a-jwt' } }
    await expect(guard.canActivate(httpContext(request))).rejects.toBeInstanceOf(
      UnauthorizedException,
    )
  })
})
