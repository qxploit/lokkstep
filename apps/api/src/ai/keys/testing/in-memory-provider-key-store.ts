// In-memory ProviderKeyStore and WorkspaceRoleReader, for unit tests only.
import type { ProviderKeyRecord, ProviderKeyStore } from '../database/provider-key-store.js'
import type { WorkspaceRole, WorkspaceRoleReader } from '../database/workspace-roles.js'

export class InMemoryProviderKeyStore implements ProviderKeyStore {
  /** Every row by id, including revoked ones; tests read and alter it directly. */
  readonly rows = new Map<string, ProviderKeyRecord>()

  async insert(record: ProviderKeyRecord): Promise<void> {
    this.rows.set(record.id, { ...record })
  }

  async findById(id: string): Promise<ProviderKeyRecord | null> {
    const row = this.rows.get(id)
    return row ? { ...row } : null
  }

  async listPersonal(ownerUserId: string): Promise<ProviderKeyRecord[]> {
    return this.active().filter((row) => row.ownerUserId === ownerUserId && !row.workspaceId)
  }

  async listForWorkspace(workspaceId: string): Promise<ProviderKeyRecord[]> {
    return this.active().filter((row) => row.workspaceId === workspaceId)
  }

  async revoke(id: string, at: Date): Promise<void> {
    const row = this.rows.get(id)
    if (!row || row.revokedAt) return
    row.revokedAt = at
    row.secret = { ...row.secret, ciphertext: Buffer.alloc(0), wrappedDataKey: Buffer.alloc(0) }
  }

  async markUsed(id: string, at: Date): Promise<void> {
    const row = this.rows.get(id)
    if (row) row.lastUsedAt = at
  }

  private active(): ProviderKeyRecord[] {
    return [...this.rows.values()]
      .filter((row) => !row.revokedAt)
      .sort((left, right) => right.createdAt.getTime() - left.createdAt.getTime())
  }
}

export class InMemoryWorkspaceRoles implements WorkspaceRoleReader {
  /** `${workspaceId}:${userId}` -> role. */
  readonly roles = new Map<string, WorkspaceRole>()

  set(workspaceId: string, userId: string, role: WorkspaceRole): void {
    this.roles.set(`${workspaceId}:${userId}`, role)
  }

  async roleOf(userId: string, workspaceId: string): Promise<WorkspaceRole | null> {
    return this.roles.get(`${workspaceId}:${userId}`) ?? null
  }
}
