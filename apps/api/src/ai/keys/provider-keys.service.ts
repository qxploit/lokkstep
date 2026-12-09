// The vault of users' own AI provider keys ("bring your own key"):
// add (verify with the provider, then encrypt and store), list (metadata
// only), revoke, list providers with their models, and resolve a key for
// one call (permission check + in-memory decryption).
//
// Rules this file enforces:
//   - The plaintext key is never logged, never returned (only label and the
//     last 4 characters), and decrypted only at call time, in memory.
//   - A personal key is usable only by the user who added it. A workspace
//     key is usable only by members holding `ai_keys:use`, and managed only
//     by members holding `ai_keys:manage` (owner/admin for now).
//   - Keys are never shared across workspaces, pooled or resold: each call
//     uses exactly the key the caller picked and is entitled to.
import { randomUUID } from 'node:crypto'
import { HttpException, HttpStatus, Inject, Injectable, Logger } from '@nestjs/common'
import type { AuthenticatedUser } from '../../auth/authenticated-user.js'
import type { AiErrorBody } from '../ai-errors.js'
import { AiDatabase } from '../database/ai-database.js'
import type { ProviderKeyRecord, ProviderKeyStore } from './database/provider-key-store.js'
import {
  type AiKeyPermission,
  roleHasPermission,
  type WorkspaceRoleReader,
} from './database/workspace-roles.js'
import type {
  CreateProviderKeyDto,
  ProviderKeyDto,
  ProviderSummaryDto,
} from './provider-keys.dto.js'
import {
  describeProviderHttpError,
  type FetchFunction,
  PROVIDER_FETCH,
  readBodySafely,
} from './providers/provider-http.js'
import {
  isProviderId,
  PROVIDER_IDS,
  PROVIDERS,
  type ProviderDefinition,
  parseModelIds,
} from './providers/provider-registry.js'
import { AI_KEY_VAULT } from './vault/create-secret-vault.js'
import type { SecretVault } from './vault/secret-vault.js'

/** How long a provider check may take before the add is refused. */
const VERIFY_TIMEOUT_MS = 15_000
/** How long a models list is reused before asking the provider again. */
const MODELS_CACHE_TTL_MS = 5 * 60 * 1000
/** Upper bound of cached models lists (one per key). */
const MODELS_CACHE_MAX_ENTRIES = 1_000

/** A key ready for one provider call. Keep it in a local variable only. */
export type ResolvedProviderKey = {
  record: ProviderKeyRecord
  provider: ProviderDefinition
  apiKey: string
}

/**
 * Associated data bound to each ciphertext: moving encrypted bytes to
 * another row (other id, owner, workspace or provider) breaks decryption.
 */
export function keyAssociatedData(
  record: Pick<ProviderKeyRecord, 'id' | 'ownerUserId' | 'workspaceId' | 'provider'>,
): string {
  return `lokkstep:ai-provider-key:v1:${record.id}:${record.ownerUserId}:${record.workspaceId ?? '-'}:${record.provider}`
}

function aiHttpError(body: AiErrorBody): HttpException {
  return new HttpException(body, body.statusCode)
}

const KEYS_NOT_CONFIGURED: AiErrorBody = {
  statusCode: HttpStatus.SERVICE_UNAVAILABLE,
  code: 'ai_keys_not_configured',
  message: 'Using your own AI provider keys is not configured on this server.',
}

const KEY_NOT_FOUND: AiErrorBody = {
  statusCode: HttpStatus.NOT_FOUND,
  code: 'ai_key_not_found',
  message: 'No such AI provider key.',
}

/** Metadata of a key as clients see it. Never includes key material. */
export function toProviderKeyDto(record: ProviderKeyRecord): ProviderKeyDto {
  return {
    id: record.id,
    provider: record.provider,
    label: record.label,
    lastFour: record.lastFour,
    workspaceId: record.workspaceId,
    createdAt: record.createdAt.toISOString(),
    lastUsedAt: record.lastUsedAt?.toISOString() ?? null,
  }
}

@Injectable()
export class ProviderKeysService {
  private readonly logger = new Logger(ProviderKeysService.name)
  private readonly modelsCache = new Map<string, { models: string[]; expiresAt: number }>()

  constructor(
    @Inject(AI_KEY_VAULT) private readonly vault: SecretVault | null,
    private readonly database: AiDatabase,
    @Inject(PROVIDER_FETCH) private readonly fetchFunction: FetchFunction,
  ) {}

  /** True when keys can be stored and used (master key and database present). */
  get isConfigured(): boolean {
    return Boolean(this.vault && this.database.keyStore && this.database.workspaceRoles)
  }

  private requireConfigured(): {
    vault: SecretVault
    store: ProviderKeyStore
    roles: WorkspaceRoleReader
  } {
    const { keyStore, workspaceRoles } = this.database
    if (!this.vault || !keyStore || !workspaceRoles) throw aiHttpError(KEYS_NOT_CONFIGURED)
    return { vault: this.vault, store: keyStore, roles: workspaceRoles }
  }

  /**
   * Throws unless the user holds `permission` in the workspace: 404 when
   * not a member (the workspace's keys are not theirs to know about), 403
   * when a member without the permission.
   */
  private async assertWorkspacePermission(
    user: AuthenticatedUser,
    workspaceId: string,
    permission: AiKeyPermission,
  ): Promise<void> {
    const { roles } = this.requireConfigured()
    const role = await roles.roleOf(user.id, workspaceId)
    if (role === null) throw aiHttpError(KEY_NOT_FOUND)
    if (!roleHasPermission(role, permission)) {
      throw aiHttpError({
        statusCode: HttpStatus.FORBIDDEN,
        code: 'ai_key_forbidden',
        message: `Your role in this workspace does not allow this (${permission}).`,
      })
    }
  }

  /** Checks the key with the provider's cheapest authenticated call. */
  private async verifyWithProvider(provider: ProviderDefinition, apiKey: string): Promise<void> {
    let response: Response
    try {
      response = await this.fetchFunction(provider.verifyUrl, {
        method: 'GET',
        headers: { ...provider.authHeaders(apiKey), Accept: 'application/json' },
        signal: AbortSignal.timeout(VERIFY_TIMEOUT_MS),
      })
    } catch (error) {
      this.logger.warn(`Verifying a ${provider.id} key failed: ${(error as Error).name}`)
      throw aiHttpError({
        statusCode: HttpStatus.BAD_GATEWAY,
        code: 'ai_key_verification_failed',
        message: `${provider.name} could not be reached to check this key. Try again.`,
      })
    }
    if (response.ok) {
      // The body (models list, key info) is not needed; drain it.
      await readBodySafely(response)
      return
    }
    const bodyText = await readBodySafely(response)
    this.logger.warn(`${provider.id} refused a key check (HTTP ${response.status}).`)
    if ([401, 402, 403].includes(response.status)) {
      throw aiHttpError(
        describeProviderHttpError(provider, response.status, response.headers, bodyText, apiKey),
      )
    }
    throw aiHttpError({
      statusCode: HttpStatus.BAD_GATEWAY,
      code: 'ai_key_verification_failed',
      message: `${provider.name} could not check this key (HTTP ${response.status}). Try again.`,
    })
  }

  /** POST /ai/keys: verifies the key with the provider, then stores it encrypted. */
  async addKey(user: AuthenticatedUser, input: CreateProviderKeyDto): Promise<ProviderKeyDto> {
    const { vault, store } = this.requireConfigured()
    if (!isProviderId(input.provider)) throw aiHttpError(KEY_NOT_FOUND)
    const provider = PROVIDERS[input.provider]
    const workspaceId = input.workspaceId ?? null
    if (workspaceId) await this.assertWorkspacePermission(user, workspaceId, 'ai_keys:manage')

    const apiKey = input.apiKey.trim()
    await this.verifyWithProvider(provider, apiKey)

    const record: Omit<ProviderKeyRecord, 'secret'> = {
      id: randomUUID(),
      ownerUserId: user.id,
      workspaceId,
      provider: provider.id,
      label: input.label.trim(),
      lastFour: apiKey.slice(-4),
      createdAt: new Date(),
      lastUsedAt: null,
      revokedAt: null,
    }
    const secret = await vault.encrypt(apiKey, keyAssociatedData(record))
    await store.insert({ ...record, secret })
    this.logger.log(
      `User ${user.id} added ${provider.id} key ${record.id}${workspaceId ? ` for workspace ${workspaceId}` : ''}.`,
    )
    return toProviderKeyDto({ ...record, secret })
  }

  /** GET /ai/keys: personal keys, or a workspace's keys usable by the caller. */
  async listKeys(user: AuthenticatedUser, workspaceId?: string): Promise<ProviderKeyDto[]> {
    const { store } = this.requireConfigured()
    if (workspaceId) {
      await this.assertWorkspacePermission(user, workspaceId, 'ai_keys:use')
      return (await store.listForWorkspace(workspaceId)).map(toProviderKeyDto)
    }
    return (await store.listPersonal(user.id)).map(toProviderKeyDto)
  }

  /** DELETE /ai/keys/:id: revokes and erases the key material. */
  async revokeKey(user: AuthenticatedUser, keyId: string): Promise<void> {
    const { store } = this.requireConfigured()
    const record = await store.findById(keyId)
    if (!record || record.revokedAt) throw aiHttpError(KEY_NOT_FOUND)
    if (record.workspaceId) {
      // The member who added it may always take it back; otherwise managers only.
      if (record.ownerUserId !== user.id) {
        await this.assertWorkspacePermission(user, record.workspaceId, 'ai_keys:manage')
      }
    } else if (record.ownerUserId !== user.id) {
      throw aiHttpError(KEY_NOT_FOUND)
    }
    await store.revoke(record.id, new Date())
    this.modelsCache.delete(record.id)
    this.logger.log(`User ${user.id} revoked ${record.provider} key ${record.id}.`)
  }

  /**
   * Finds a key the user may use for a call and decrypts it in memory.
   * The returned apiKey must only live in the caller's local variables.
   */
  async resolveForUse(user: AuthenticatedUser, keyId: string): Promise<ResolvedProviderKey> {
    const { vault, store } = this.requireConfigured()
    const record = await store.findById(keyId)
    if (!record || record.revokedAt || !isProviderId(record.provider)) {
      throw aiHttpError(KEY_NOT_FOUND)
    }
    if (record.workspaceId) {
      await this.assertWorkspacePermission(user, record.workspaceId, 'ai_keys:use')
    } else if (record.ownerUserId !== user.id) {
      throw aiHttpError(KEY_NOT_FOUND)
    }
    let apiKey: string
    try {
      apiKey = await vault.decrypt(record.secret, keyAssociatedData(record))
    } catch (error) {
      this.logger.error(
        `Provider key ${record.id} could not be decrypted: ${(error as Error).name}`,
      )
      throw aiHttpError({
        statusCode: HttpStatus.SERVICE_UNAVAILABLE,
        code: 'ai_keys_not_configured',
        message: 'This key cannot be used right now. Add it again if the problem persists.',
      })
    }
    return { record, provider: PROVIDERS[record.provider], apiKey }
  }

  /** Records that a key was just used (best effort). */
  async markUsed(keyId: string): Promise<void> {
    try {
      await this.database.keyStore?.markUsed(keyId, new Date())
    } catch (error) {
      this.logger.warn(`Updating last use of key ${keyId} failed: ${(error as Error).name}`)
    }
  }

  /**
   * GET /ai/providers: the registry, with the models list of each provider
   * the user has a key for (read with the newest key, cached 5 minutes).
   */
  async listProviders(
    user: AuthenticatedUser,
    workspaceId?: string,
  ): Promise<ProviderSummaryDto[]> {
    // Without the vault the registry is still useful (names, docs), just with no models.
    const keys = this.isConfigured ? await this.listKeys(user, workspaceId) : []
    return Promise.all(
      PROVIDER_IDS.map(async (id) => {
        const provider = PROVIDERS[id]
        const newestKey = keys.find((key) => key.provider === id)
        return {
          id,
          name: provider.name,
          docsUrl: provider.docsUrl,
          hasKey: Boolean(newestKey),
          models: newestKey ? await this.modelsFor(user, newestKey.id) : null,
        }
      }),
    )
  }

  /** Models visible to a key, from the cache or the provider; null on failure. */
  private async modelsFor(user: AuthenticatedUser, keyId: string): Promise<string[] | null> {
    const cached = this.modelsCache.get(keyId)
    if (cached && cached.expiresAt > Date.now()) return cached.models
    try {
      const { provider, apiKey } = await this.resolveForUse(user, keyId)
      const response = await this.fetchFunction(provider.modelsUrl, {
        method: 'GET',
        headers: { ...provider.authHeaders(apiKey), Accept: 'application/json' },
        signal: AbortSignal.timeout(VERIFY_TIMEOUT_MS),
      })
      if (!response.ok) {
        await readBodySafely(response)
        this.logger.warn(`Listing ${provider.id} models failed (HTTP ${response.status}).`)
        return null
      }
      const models = parseModelIds(provider.modelsShape, await response.json()).sort()
      if (this.modelsCache.size >= MODELS_CACHE_MAX_ENTRIES) this.modelsCache.clear()
      this.modelsCache.set(keyId, { models, expiresAt: Date.now() + MODELS_CACHE_TTL_MS })
      return models
    } catch (error) {
      this.logger.warn(`Listing models for key ${keyId} failed: ${(error as Error).name}`)
      return null
    }
  }
}
