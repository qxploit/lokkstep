// ProviderKeyStore backed by the ai.provider_keys table (Drizzle ORM).
import { and, desc, eq, isNull } from 'drizzle-orm'
import type { PostgresJsDatabase } from 'drizzle-orm/postgres-js'
import { type aiTables, providerKeys } from '../../database/ai.schema.js'
import type { ProviderKeyRecord, ProviderKeyStore } from './provider-key-store.js'

type ProviderKeyRow = typeof providerKeys.$inferSelect

function toRecord(row: ProviderKeyRow): ProviderKeyRecord {
  return {
    id: row.id,
    ownerUserId: row.ownerUserId,
    workspaceId: row.workspaceId,
    provider: row.provider,
    label: row.label,
    secret: {
      ciphertext: row.ciphertext,
      iv: row.iv,
      authTag: row.authTag,
      wrappedDataKey: row.wrappedDataKey,
      keyVersion: row.keyVersion,
    },
    lastFour: row.lastFour,
    createdAt: row.createdAt,
    lastUsedAt: row.lastUsedAt,
    revokedAt: row.revokedAt,
  }
}

export class DrizzleProviderKeyStore implements ProviderKeyStore {
  constructor(private readonly database: PostgresJsDatabase<typeof aiTables>) {}

  async insert(record: ProviderKeyRecord): Promise<void> {
    await this.database.insert(providerKeys).values({
      id: record.id,
      ownerUserId: record.ownerUserId,
      workspaceId: record.workspaceId,
      provider: record.provider,
      label: record.label,
      ciphertext: record.secret.ciphertext,
      iv: record.secret.iv,
      authTag: record.secret.authTag,
      wrappedDataKey: record.secret.wrappedDataKey,
      keyVersion: record.secret.keyVersion,
      lastFour: record.lastFour,
      createdAt: record.createdAt,
    })
  }

  async findById(id: string): Promise<ProviderKeyRecord | null> {
    const [row] = await this.database
      .select()
      .from(providerKeys)
      .where(eq(providerKeys.id, id))
      .limit(1)
    return row ? toRecord(row) : null
  }

  async listPersonal(ownerUserId: string): Promise<ProviderKeyRecord[]> {
    const rows = await this.database
      .select()
      .from(providerKeys)
      .where(
        and(
          eq(providerKeys.ownerUserId, ownerUserId),
          isNull(providerKeys.workspaceId),
          isNull(providerKeys.revokedAt),
        ),
      )
      .orderBy(desc(providerKeys.createdAt))
    return rows.map(toRecord)
  }

  async listForWorkspace(workspaceId: string): Promise<ProviderKeyRecord[]> {
    const rows = await this.database
      .select()
      .from(providerKeys)
      .where(and(eq(providerKeys.workspaceId, workspaceId), isNull(providerKeys.revokedAt)))
      .orderBy(desc(providerKeys.createdAt))
    return rows.map(toRecord)
  }

  async revoke(id: string, at: Date): Promise<void> {
    await this.database
      .update(providerKeys)
      .set({
        revokedAt: at,
        // Crypto-shredding: without these bytes the key can never be decrypted again.
        ciphertext: Buffer.alloc(0),
        wrappedDataKey: Buffer.alloc(0),
      })
      .where(and(eq(providerKeys.id, id), isNull(providerKeys.revokedAt)))
  }

  async markUsed(id: string, at: Date): Promise<void> {
    await this.database.update(providerKeys).set({ lastUsedAt: at }).where(eq(providerKeys.id, id))
  }
}
