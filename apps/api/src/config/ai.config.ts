// Typed settings for the AI assistant (Anthropic Claude API), read from the
// environment under the "ai" namespace (inject with @Inject(aiConfig.KEY)).
//
// Everything is optional on purpose: without ANTHROPIC_API_KEY the gateway
// still starts and every /ai route answers 503 "AI is not configured", so
// developers who do not work on the assistant need no Anthropic account.
// The API key read here is never logged and never put in error messages.
import { registerAs } from '@nestjs/config'

/**
 * Model used by the "default" tier: Claude Opus 5.5, the most capable
 * general model in the current Claude lineup (checked against the official
 * models overview on 2026-12-08). Override with AI_MODEL_DEFAULT.
 */
export const DEFAULT_MODEL_DEFAULT_TIER = 'claude-opus-5-5'
/**
 * Model used by the "fast" tier: Claude Sonnet 5.5, the current model with
 * the best combination of speed and intelligence. Set AI_MODEL_FAST to
 * claude-haiku-5-5 for the fastest and cheapest option instead.
 */
export const DEFAULT_MODEL_FAST_TIER = 'claude-sonnet-5-5'
/**
 * Upper bound of generated tokens for one reply. Large enough for long
 * answers, small enough that one reply cannot eat a large part of a monthly
 * quota. The current models accept up to 128K when streaming.
 */
const DEFAULT_MAX_OUTPUT_TOKENS = 16_000
const MAX_OUTPUT_TOKENS_LIMIT = 128_000

/** The plans of the billing catalog; "free" means no paid subscription. */
export const AI_PLANS = ['free', 'pro', 'business', 'max'] as const
export type AiPlan = (typeof AI_PLANS)[number]

/**
 * Monthly token quota per user, by plan.
 *
 * PLACEHOLDER NUMBERS, NOT DECIDED: they only exist so metering can be
 * built and tested. Set the real values with AI_QUOTA_<PLAN>_TOKENS once
 * the pricing of the assistant is decided.
 */
const PLACEHOLDER_MONTHLY_TOKEN_QUOTAS: Record<AiPlan, number> = {
  free: 50_000,
  pro: 2_000_000,
  business: 5_000_000,
  max: 20_000_000,
}

/** How much the model thinks before answering; see the "effort" parameter docs. */
export const AI_EFFORT_LEVELS = ['low', 'medium', 'high', 'xhigh', 'max'] as const
export type AiEffort = (typeof AI_EFFORT_LEVELS)[number]

/** Returns the trimmed value, or null when the variable is unset or blank. */
function readOptional(rawValue: string | undefined): string | null {
  const value = rawValue?.trim()
  return value ? value : null
}

/** Parses a positive integer setting, refusing anything else at startup. */
function parsePositiveInteger(
  name: string,
  rawValue: string | undefined,
  fallback: number,
  max = Number.MAX_SAFE_INTEGER,
): number {
  if (rawValue === undefined || rawValue.trim() === '') return fallback
  const value = Number(rawValue.replaceAll('_', ''))
  if (!Number.isInteger(value) || value < 0 || value > max) {
    throw new Error(`${name} must be an integer between 0 and ${max}, got "${rawValue}"`)
  }
  return value
}

/** Parses an effort level, refusing unknown values at startup. */
function parseEffort(name: string, rawValue: string | undefined, fallback: AiEffort): AiEffort {
  const value = rawValue?.trim()
  if (!value) return fallback
  if (!(AI_EFFORT_LEVELS as readonly string[]).includes(value)) {
    throw new Error(`${name} must be one of ${AI_EFFORT_LEVELS.join(', ')}, got "${value}"`)
  }
  return value as AiEffort
}

export const aiConfig = registerAs('ai', () => ({
  /**
   * Anthropic API key (sk-ant-...). Null switches the assistant off (503).
   * Keep the real key in apps/api/.env (untracked) or a secrets manager.
   */
  anthropicApiKey: readOptional(process.env.ANTHROPIC_API_KEY),
  /** Model per tier; the client picks the tier, never the model id. */
  models: {
    default: readOptional(process.env.AI_MODEL_DEFAULT) ?? DEFAULT_MODEL_DEFAULT_TIER,
    fast: readOptional(process.env.AI_MODEL_FAST) ?? DEFAULT_MODEL_FAST_TIER,
  },
  /**
   * Effort per tier. Claude Opus 5.5 defaults to "medium" when the field is
   * omitted, so it is always sent explicitly to keep behaviour predictable.
   */
  effort: {
    default: parseEffort('AI_EFFORT_DEFAULT', process.env.AI_EFFORT_DEFAULT, 'medium'),
    fast: parseEffort('AI_EFFORT_FAST', process.env.AI_EFFORT_FAST, 'low'),
  },
  /** max_tokens of every request. */
  maxOutputTokens: parsePositiveInteger(
    'AI_MAX_OUTPUT_TOKENS',
    process.env.AI_MAX_OUTPUT_TOKENS,
    DEFAULT_MAX_OUTPUT_TOKENS,
    MAX_OUTPUT_TOKENS_LIMIT,
  ),
  /** Monthly token quota per plan (placeholders until decided, see above). */
  monthlyTokenQuotas: {
    free: parsePositiveInteger(
      'AI_QUOTA_FREE_TOKENS',
      process.env.AI_QUOTA_FREE_TOKENS,
      PLACEHOLDER_MONTHLY_TOKEN_QUOTAS.free,
    ),
    pro: parsePositiveInteger(
      'AI_QUOTA_PRO_TOKENS',
      process.env.AI_QUOTA_PRO_TOKENS,
      PLACEHOLDER_MONTHLY_TOKEN_QUOTAS.pro,
    ),
    business: parsePositiveInteger(
      'AI_QUOTA_BUSINESS_TOKENS',
      process.env.AI_QUOTA_BUSINESS_TOKENS,
      PLACEHOLDER_MONTHLY_TOKEN_QUOTAS.business,
    ),
    max: parsePositiveInteger(
      'AI_QUOTA_MAX_TOKENS',
      process.env.AI_QUOTA_MAX_TOKENS,
      PLACEHOLDER_MONTHLY_TOKEN_QUOTAS.max,
    ),
  } satisfies Record<AiPlan, number>,
  /**
   * Postgres connection string for the `ai` schema (same database and
   * variable as billing). Without it usage cannot be metered, so the
   * assistant is treated as not configured: it never runs unmetered.
   */
  databaseUrl: readOptional(process.env.DATABASE_URL),
  /**
   * Master key of the vault that stores users' own AI provider keys
   * (AI_KEYS_MASTER_KEY: 32 random bytes, base64). Kept as the raw string
   * here; src/ai/keys/vault parses it and switches the vault off (503 on
   * /ai/keys and on chats with a keyId) when it is missing or malformed.
   * Everything else in the AI module works without it. Never logged.
   */
  keysMasterKey: readOptional(process.env.AI_KEYS_MASTER_KEY),
}))

/** Shape of the "ai" settings, for constructor injection. */
export type AiConfig = ReturnType<typeof aiConfig>

/** The two tiers a client may ask for. */
export type AiTier = keyof AiConfig['models']
