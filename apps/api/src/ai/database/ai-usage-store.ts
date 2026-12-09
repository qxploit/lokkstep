// What the AI code needs from storage, as an interface, so unit tests can run
// against an in-memory implementation (testing/in-memory-ai-usage-store.ts)
// and production uses Drizzle (drizzle-ai-usage-store.ts).

/** One metered model call (Lokkstep's Claude key, or the user's own key). */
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
  /** True for calls made with the user's own provider key: never counted in quotas. */
  byo?: boolean
  /** Provider id; 'anthropic' when omitted (the Lokkstep-paid assistant). */
  provider?: string
  /** The provider_keys row used by a BYO call. */
  providerKeyId?: string | null
  createdAt?: Date
}

/** Sums of a user's plan usage over a period (BYO calls excluded). */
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
  /** Totals of the user's non-BYO events created at or after `since`. */
  sumUsageSince(fusionAuthUserId: string, since: Date): Promise<UsageTotals>
}
