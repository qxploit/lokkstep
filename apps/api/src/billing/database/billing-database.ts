// Owns the Postgres connection pool used by billing.
//
// postgres.js connects lazily (on the first query), so creating the pool at
// startup never fails, even when Postgres is down: the gateway boots and only
// billing requests report the problem. The pool is closed when Nest shuts
// down so the process can exit cleanly.
import { Inject, Injectable, Logger, type OnApplicationShutdown } from '@nestjs/common'
import { drizzle } from 'drizzle-orm/postgres-js'
import postgres from 'postgres'
import { type BillingConfig, billingConfig } from '../../config/billing.config.js'
import { billingTables } from './billing.schema.js'
import type { BillingStore } from './billing-store.js'
import { DrizzleBillingStore } from './drizzle-billing-store.js'

/** Upper bound of open connections from the gateway; billing traffic is light. */
const MAX_CONNECTIONS = 5

@Injectable()
export class BillingDatabase implements OnApplicationShutdown {
  private readonly logger = new Logger(BillingDatabase.name)
  private readonly client: postgres.Sql | null
  /** The store, or null when DATABASE_URL is not set. */
  readonly store: BillingStore | null

  constructor(@Inject(billingConfig.KEY) config: BillingConfig) {
    if (!config.databaseUrl) {
      this.client = null
      this.store = null
      return
    }
    this.client = postgres(config.databaseUrl, {
      max: MAX_CONNECTIONS,
      // Postgres NOTICE messages (e.g. "schema already exists") are noise here.
      onnotice: () => {},
    })
    this.store = new DrizzleBillingStore(drizzle(this.client, { schema: billingTables }))
  }

  async onApplicationShutdown(): Promise<void> {
    if (!this.client) return
    try {
      await this.client.end({ timeout: 5 })
    } catch (error) {
      // Never include the connection string: it carries the password.
      this.logger.warn(`Closing the billing database pool failed: ${(error as Error).name}`)
    }
  }
}
