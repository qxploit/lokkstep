// Metering of the assistant: which plan a user is on, how many tokens they
// used this month, whether they may start another reply, and recording each
// reply's usage in the `ai` schema.
//
// Quotas are monthly, per user, in tokens, and reset on the first day of
// each calendar month (UTC). Tokens counted: input + output + prompt cache
// writes + prompt cache reads, i.e. everything the model processed.
import { HttpException, HttpStatus, Inject, Injectable, Logger } from '@nestjs/common'
import type { AuthenticatedUser } from '../auth/authenticated-user.js'
import { pickCurrentSubscription } from '../billing/billing.service.js'
import { BillingDatabase } from '../billing/database/billing-database.js'
import type { SubscriptionRecord } from '../billing/database/billing-store.js'
import { type AiConfig, type AiPlan, type AiTier, aiConfig } from '../config/ai.config.js'
import type { AiUsageDto } from './ai.dto.js'
import type { AiErrorBody } from './ai-errors.js'
import { estimateCostMicroUsd, quotaTokens, type TokenUsage } from './ai-pricing.js'
import { AiDatabase } from './database/ai-database.js'
import type { AiUsageStore } from './database/ai-usage-store.js'

/**
 * Subscription statuses that unlock the paid plan's quota. past_due keeps it
 * during Stripe's payment retries; unpaid, incomplete and paused do not.
 */
const ENTITLED_SUBSCRIPTION_STATUSES = new Set(['active', 'trialing', 'past_due'])

/** lokkstep_<plan>_<interval> -> plan, e.g. lokkstep_business_yearly -> business. */
const PLAN_LOOKUP_KEY_PATTERN = /^lokkstep_(pro|business|max)_[a-z]+$/

/** Body of the 429 answer when the monthly quota is used up. */
export type QuotaExhaustedBody = AiErrorBody & {
  code: 'ai_quota_exhausted'
  plan: AiPlan
  quotaTokens: number
  usedTokens: number
  resetsAt: string
}

/** Maps a subscription (or none) to the plan whose quota applies. */
export function planFromSubscription(subscription: SubscriptionRecord | null): AiPlan {
  if (!subscription || !ENTITLED_SUBSCRIPTION_STATUSES.has(subscription.status)) return 'free'
  const match = PLAN_LOOKUP_KEY_PATTERN.exec(subscription.priceLookupKey ?? '')
  return (match?.[1] as AiPlan | undefined) ?? 'free'
}

/** First instant of the month of `now`, and of the next month, in UTC. */
export function currentQuotaPeriod(now: Date): { start: Date; end: Date } {
  const start = new Date(Date.UTC(now.getUTCFullYear(), now.getUTCMonth(), 1))
  const end = new Date(Date.UTC(now.getUTCFullYear(), now.getUTCMonth() + 1, 1))
  return { start, end }
}

@Injectable()
export class AiUsageService {
  private readonly logger = new Logger(AiUsageService.name)

  constructor(
    @Inject(aiConfig.KEY) private readonly config: AiConfig,
    private readonly aiDatabase: AiDatabase,
    private readonly billingDatabase: BillingDatabase,
  ) {}

  /** The usage store; routes are guarded, so null here means a wiring bug. */
  private get store(): AiUsageStore {
    if (!this.aiDatabase.store) throw meteringUnavailable()
    return this.aiDatabase.store
  }

  /** The plan of the user, from the billing tables (Free without a subscription). */
  async getPlan(user: AuthenticatedUser): Promise<AiPlan> {
    const billingStore = this.billingDatabase.store
    if (!billingStore) return 'free'
    const subscriptions = await billingStore.findSubscriptionsByUserId(user.id)
    return planFromSubscription(pickCurrentSubscription(subscriptions))
  }

  /** This month's usage and quota of the user (GET /ai/usage). */
  async getMonthlyUsage(user: AuthenticatedUser, now = new Date()): Promise<AiUsageDto> {
    const period = currentQuotaPeriod(now)
    let plan: AiPlan
    let totals: Awaited<ReturnType<AiUsageStore['sumUsageSince']>>
    try {
      ;[plan, totals] = await Promise.all([
        this.getPlan(user),
        this.store.sumUsageSince(user.id, period.start),
      ])
    } catch (error) {
      if (error instanceof HttpException) throw error
      // Database down: refuse rather than let replies run unmetered.
      this.logger.error(`Reading AI usage failed: ${(error as Error).name}`)
      throw meteringUnavailable()
    }
    const quota = this.config.monthlyTokenQuotas[plan]
    const used = quotaTokens(totals)
    return {
      plan,
      periodStart: period.start.toISOString(),
      resetsAt: period.end.toISOString(),
      quotaTokens: quota,
      usedTokens: used,
      remainingTokens: Math.max(0, quota - used),
      inputTokens: totals.inputTokens,
      outputTokens: totals.outputTokens,
      cacheCreationInputTokens: totals.cacheCreationInputTokens,
      cacheReadInputTokens: totals.cacheReadInputTokens,
      requests: totals.requests,
      costEstimateUsd: totals.costEstimateMicroUsd / 1_000_000,
    }
  }

  /**
   * Checked BEFORE every call to the Claude API: throws 429 with a payload
   * the app can show when the monthly quota is used up. A reply that starts
   * just under the quota may finish above it; the next request is refused.
   */
  async assertWithinQuota(user: AuthenticatedUser, now = new Date()): Promise<AiUsageDto> {
    const usage = await this.getMonthlyUsage(user, now)
    if (usage.usedTokens >= usage.quotaTokens) {
      const body: QuotaExhaustedBody = {
        statusCode: HttpStatus.TOO_MANY_REQUESTS,
        code: 'ai_quota_exhausted',
        message: `You have used your monthly assistant quota for the ${usage.plan} plan. It resets on ${usage.resetsAt.slice(0, 10)}.`,
        plan: usage.plan,
        quotaTokens: usage.quotaTokens,
        usedTokens: usage.usedTokens,
        resetsAt: usage.resetsAt,
      }
      throw new HttpException(body, HttpStatus.TOO_MANY_REQUESTS)
    }
    return usage
  }

  /**
   * Records one reply. Never throws: the reply already happened, so a
   * storage failure is logged (for follow-up) instead of breaking the
   * answer the user is reading. Returns the estimated cost in micro-USD.
   */
  async recordUsage(params: {
    user: AuthenticatedUser
    tier: AiTier
    /** Usage per model: more than one entry when a fallback model answered. */
    usageByModel: Array<{ model: string; usage: TokenUsage }>
    stopReason: string | null
    aborted: boolean
  }): Promise<number> {
    const usage = sumUsage(params.usageByModel.map((entry) => entry.usage))
    const cost = params.usageByModel.reduce(
      (total, entry) => total + estimateCostMicroUsd(entry.model, entry.usage),
      0,
    )
    // The model that produced the final answer is the last one.
    const model = params.usageByModel.at(-1)?.model ?? 'unknown'
    try {
      await this.store.insertUsageEvent({
        fusionAuthUserId: params.user.id,
        model,
        tier: params.tier,
        ...usage,
        costEstimateMicroUsd: cost,
        stopReason: params.stopReason,
        aborted: params.aborted,
      })
    } catch (error) {
      this.logger.error(
        `Recording AI usage failed for user ${params.user.id} (${quotaTokens(usage)} tokens): ${(error as Error).name}`,
      )
    }
    return cost
  }

  /**
   * Records one reply made with the user's own provider key. Stored with
   * `byo: true`, so it shows in the user's history but never counts against
   * the Lokkstep plan quota; cost is 0 because the provider bills the key
   * owner directly. Never throws, like recordUsage.
   */
  async recordOwnKeyUsage(params: {
    user: AuthenticatedUser
    provider: string
    providerKeyId: string
    model: string
    usage: TokenUsage
    stopReason: string | null
    aborted: boolean
  }): Promise<void> {
    try {
      await this.store.insertUsageEvent({
        fusionAuthUserId: params.user.id,
        model: params.model,
        tier: 'byo',
        ...params.usage,
        costEstimateMicroUsd: 0,
        stopReason: params.stopReason,
        aborted: params.aborted,
        byo: true,
        provider: params.provider,
        providerKeyId: params.providerKeyId,
      })
    } catch (error) {
      this.logger.error(
        `Recording own-key AI usage failed for user ${params.user.id}: ${(error as Error).name}`,
      )
    }
  }
}

/** Adds several token usages together. */
export function sumUsage(usages: TokenUsage[]): TokenUsage {
  return usages.reduce<TokenUsage>(
    (total, usage) => ({
      inputTokens: total.inputTokens + usage.inputTokens,
      outputTokens: total.outputTokens + usage.outputTokens,
      cacheCreationInputTokens: total.cacheCreationInputTokens + usage.cacheCreationInputTokens,
      cacheReadInputTokens: total.cacheReadInputTokens + usage.cacheReadInputTokens,
    }),
    { inputTokens: 0, outputTokens: 0, cacheCreationInputTokens: 0, cacheReadInputTokens: 0 },
  )
}

/** 503 when usage cannot be read or stored: replies never run unmetered. */
function meteringUnavailable(): HttpException {
  const body: AiErrorBody = {
    statusCode: HttpStatus.SERVICE_UNAVAILABLE,
    code: 'ai_metering_unavailable',
    message: 'The assistant is temporarily unavailable. Try again in a moment.',
  }
  return new HttpException(body, HttpStatus.SERVICE_UNAVAILABLE)
}
