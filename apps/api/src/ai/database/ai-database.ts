// Owns the Postgres connection pool used by the AI module (`ai` schema).
//
// postgres.js connects lazily, so creating the pool never fails at startup,
// even when Postgres is down. The pool is closed when Nest shuts down.
import { Inject, Injectable, Logger, type OnApplicationShutdown } from '@nestjs/common'
import { drizzle } from 'drizzle-orm/postgres-js'
import postgres from 'postgres'
import { type AiConfig, aiConfig } from '../../config/ai.config.js'
import { DrizzleProviderKeyStore } from '../keys/database/drizzle-provider-key-store.js'
import type { ProviderKeyStore } from '../keys/database/provider-key-store.js'
import {
  PostgresWorkspaceRoleReader,
  type WorkspaceRoleReader,
} from '../keys/database/workspace-roles.js'
import { aiTables } from './ai.schema.js'
import type { AiUsageStore } from './ai-usage-store.js'
import { DrizzleAiUsageStore } from './drizzle-ai-usage-store.js'

/** Upper bound of open connections; one insert and one SUM per chat request. */
const MAX_CONNECTIONS = 5

@Injectable()
export class AiDatabase implements OnApplicationShutdown {
  private readonly logger = new Logger(AiDatabase.name)
  private readonly client: postgres.Sql | null
  /** The usage store, or null when DATABASE_URL is not set. */
  readonly store: AiUsageStore | null
  /** Users' own provider keys (encrypted), or null when DATABASE_URL is not set. */
  readonly keyStore: ProviderKeyStore | null
  /** Read-only view of the core's workspace memberships, for shared keys. */
  readonly workspaceRoles: WorkspaceRoleReader | null

  constructor(@Inject(aiConfig.KEY) config: AiConfig) {
    if (!config.databaseUrl) {
      this.client = null
      this.store = null
      this.keyStore = null
      this.workspaceRoles = null
      return
    }
    this.client = postgres(config.databaseUrl, { max: MAX_CONNECTIONS, onnotice: () => {} })
    const database = drizzle(this.client, { schema: aiTables })
    this.store = new DrizzleAiUsageStore(database)
    this.keyStore = new DrizzleProviderKeyStore(database)
    this.workspaceRoles = new PostgresWorkspaceRoleReader(database)
  }

  async onApplicationShutdown(): Promise<void> {
    if (!this.client) return
    try {
      await this.client.end({ timeout: 5 })
    } catch (error) {
      // Never include the connection string: it carries the password.
      this.logger.warn(`Closing the AI database pool failed: ${(error as Error).name}`)
    }
  }
}
