// AiUsageStore kept in memory, for unit tests only (no Postgres needed).
import type { AiUsageStore, UsageEventRecord, UsageTotals } from '../database/ai-usage-store.js'

export class InMemoryAiUsageStore implements AiUsageStore {
  /** Every recorded event, oldest first; tests read it directly. */
  readonly events: UsageEventRecord[] = []

  async insertUsageEvent(event: UsageEventRecord): Promise<void> {
    this.events.push({ ...event, createdAt: event.createdAt ?? new Date() })
  }

  async sumUsageSince(fusionAuthUserId: string, since: Date): Promise<UsageTotals> {
    const totals: UsageTotals = {
      inputTokens: 0,
      outputTokens: 0,
      cacheCreationInputTokens: 0,
      cacheReadInputTokens: 0,
      costEstimateMicroUsd: 0,
      requests: 0,
    }
    for (const event of this.events) {
      if (event.fusionAuthUserId !== fusionAuthUserId) continue
      if ((event.createdAt ?? new Date()) < since) continue
      if (event.byo) continue
      totals.inputTokens += event.inputTokens
      totals.outputTokens += event.outputTokens
      totals.cacheCreationInputTokens += event.cacheCreationInputTokens
      totals.cacheReadInputTokens += event.cacheReadInputTokens
      totals.costEstimateMicroUsd += event.costEstimateMicroUsd
      totals.requests += 1
    }
    return totals
  }
}
