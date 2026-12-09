// What the key vault needs from storage, as an interface: Postgres in
// production (drizzle-provider-key-store.ts), memory in unit tests
// (testing/in-memory-provider-key-store.ts).
import type { EncryptedSecret } from '../vault/secret-vault.js'

/** One stored provider key: metadata plus its encrypted material. */
export type ProviderKeyRecord = {
  id: string
  ownerUserId: string
  /** null for a personal key. */
  workspaceId: string | null
  provider: string
  label: string
  secret: EncryptedSecret
  lastFour: string
  createdAt: Date
  lastUsedAt: Date | null
  revokedAt: Date | null
}

export interface ProviderKeyStore {
  insert(record: ProviderKeyRecord): Promise<void>
  /** The key, revoked or not; null when there is no such id. */
  findById(id: string): Promise<ProviderKeyRecord | null>
  /** Active (not revoked) personal keys of the user, newest first. */
  listPersonal(ownerUserId: string): Promise<ProviderKeyRecord[]>
  /** Active keys of the workspace, newest first. */
  listForWorkspace(workspaceId: string): Promise<ProviderKeyRecord[]>
  /** Marks the key revoked and erases its encrypted material. */
  revoke(id: string, at: Date): Promise<void>
  markUsed(id: string, at: Date): Promise<void>
}
