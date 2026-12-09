// AiUsageStore backed by Postgres through Drizzle ORM (postgres.js driver).
import { type AnyColumn, and, count, eq, gte, sql } from 'drizzle-orm'
import type { PostgresJsDatabase } from 'drizzle-orm/postgres-js'
import { type aiTables, usageEvents } from './ai.schema.js'
import type { AiUsageStore, UsageEventRecord, UsageTotals } from './ai-usage-store.js'

/**
 * SUM() of a bigint/integer column comes back from Postgres as numeric
 * (a string in postgres.js); coalesce to 0 and cast to bigint, then map to
 * a JS number (safe: per-user monthly sums stay far below 2^53).
 */
function sumColumn(column: AnyColumn) {
  return sql<string>`coalesce(sum(${column}), 0)::bigint`
}

export class DrizzleAiUsageStore implements AiUsageStore {
  constructor(private readonly database: PostgresJsDatabase<typeof aiTables>) {}

  async insertUsageEvent(event: UsageEventRecord): Promise<void> {
    await this.database.insert(usageEvents).values({
      fusionAuthUserId: event.fusionAuthUserId,
      model: event.model,
      tier: event.tier,
      inputTokens: event.inputTokens,
      outputTokens: event.outputTokens,
      cacheCreationInputTokens: event.cacheCreationInputTokens,
      cacheReadInputTokens: event.cacheReadInputTokens,
      costEstimateMicroUsd: event.costEstimateMicroUsd,
      stopReason: event.stopReason,
      aborted: event.aborted,
      byo: event.byo ?? false,
      provider: event.provider ?? 'anthropic',
      providerKeyId: event.providerKeyId ?? null,
    })
  }

  async sumUsageSince(fusionAuthUserId: string, since: Date): Promise<UsageTotals> {
    const [row] = await this.database
      .select({
        inputTokens: sumColumn(usageEvents.inputTokens),
        outputTokens: sumColumn(usageEvents.outputTokens),
        cacheCreationInputTokens: sumColumn(usageEvents.cacheCreationInputTokens),
        cacheReadInputTokens: sumColumn(usageEvents.cacheReadInputTokens),
        costEstimateMicroUsd: sumColumn(usageEvents.costEstimateMicroUsd),
        requests: count(),
      })
      .from(usageEvents)
      .where(
        and(
          eq(usageEvents.fusionAuthUserId, fusionAuthUserId),
          gte(usageEvents.createdAt, since),
          // Calls made with the user's own key are paid by the user: not plan usage.
          eq(usageEvents.byo, false),
        ),
      )
    return {
      inputTokens: Number(row?.inputTokens ?? 0),
      outputTokens: Number(row?.outputTokens ?? 0),
      cacheCreationInputTokens: Number(row?.cacheCreationInputTokens ?? 0),
      cacheReadInputTokens: Number(row?.cacheReadInputTokens ?? 0),
      costEstimateMicroUsd: Number(row?.costEstimateMicroUsd ?? 0),
      requests: Number(row?.requests ?? 0),
    }
  }
}
