// Tables of the `ai` Postgres schema, declared with Drizzle ORM.
//
// Like billing, the assistant keeps its data in its own schema of the shared
// Lokkstep database, so it never touches the Rust core's tables or billing's.
// Only metering lives here for now: one row per call to the Claude API.
// Conversations themselves are NOT stored on the server.
//
// After changing this file, run `bun run db:generate:ai` in apps/api to
// write a new SQL migration, then `bun run db:migrate:ai` to apply it.
import {
  bigint,
  bigserial,
  boolean,
  index,
  integer,
  pgSchema,
  text,
  timestamp,
} from 'drizzle-orm/pg-core'

/** The dedicated Postgres schema for AI data. */
export const aiSchema = pgSchema('ai')

/**
 * One row per Claude API call made for a user, written when the reply ends
 * (completed, stopped by the user, or failed after it started). Monthly
 * quotas are computed by summing these rows.
 */
export const usageEvents = aiSchema.table(
  'usage_events',
  {
    id: bigserial('id', { mode: 'number' }).primaryKey(),
    /** FusionAuth user Id (the access token's `sub`). */
    fusionAuthUserId: text('fusionauth_user_id').notNull(),
    /** Model that served the reply as reported by the API (may be a fallback model). */
    model: text('model').notNull(),
    /** Tier the client asked for: default | fast. */
    tier: text('tier').notNull(),
    /** Uncached input tokens. */
    inputTokens: integer('input_tokens').notNull(),
    /** Generated tokens (thinking included). Estimated when `aborted` is true. */
    outputTokens: integer('output_tokens').notNull(),
    /** Input tokens written to the prompt cache (billed at 1.25x input). */
    cacheCreationInputTokens: integer('cache_creation_input_tokens').notNull().default(0),
    /** Input tokens read from the prompt cache (billed at a fraction of input). */
    cacheReadInputTokens: integer('cache_read_input_tokens').notNull().default(0),
    /**
     * Estimated cost in millionths of a US dollar (1 USD = 1,000,000),
     * from the public list prices in ai-pricing.ts. An estimate for
     * dashboards and quotas, not an invoice.
     */
    costEstimateMicroUsd: bigint('cost_estimate_micro_usd', { mode: 'number' }).notNull(),
    /** API stop reason (end_turn, max_tokens, refusal...) or null when cut short. */
    stopReason: text('stop_reason'),
    /** True when the user stopped the reply or the stream failed midway. */
    aborted: boolean('aborted').notNull().default(false),
    createdAt: timestamp('created_at', { withTimezone: true }).notNull().defaultNow(),
  },
  // Every quota check sums one user's rows since the start of the month.
  (table) => [
    index('usage_events_user_created_at_idx').on(table.fusionAuthUserId, table.createdAt),
  ],
)

/** Every AI table, passed to Drizzle so queries are typed. */
export const aiTables = { usageEvents }
