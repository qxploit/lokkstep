// What the AI code needs from storage, as an interface, so unit tests can run
// against an in-memory implementation (testing/in-memory-ai-usage-store.ts)
// and production uses Drizzle (drizzle-ai-usage-store.ts).

/** One metered Claude API call. */
export type UsageEventRecord = {
  fusionAuthUserId: string
  model: string
  tier: string
  inputTokens: number
  outputTokens: number
  cacheCreationInputTokens: number
  cacheReadInputTokens: number
  costEstimateMicroUsd: number
  stopReason: string | null
  aborted: boolean
  createdAt?: Date
}

/** Sums of a user's usage over a period. */
export type UsageTotals = {
  inputTokens: number
  outputTokens: number
  cacheCreationInputTokens: number
  cacheReadInputTokens: number
  costEstimateMicroUsd: number
  requests: number
}

export interface AiUsageStore {
  insertUsageEvent(event: UsageEventRecord): Promise<void>
  /** Totals of the user's events created at or after `since`. */
  sumUsageSince(fusionAuthUserId: string, since: Date): Promise<UsageTotals>
}
