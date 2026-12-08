// List prices of the Claude models the assistant may use, to estimate what
// each reply costs. Source: the official pricing page
// (platform.claude.com/docs/en/about-claude/pricing), read on 2026-12-08.
// Standard (global) routing, 5-minute cache writes, no batch discount.
//
// The estimate is for dashboards and quota reporting only; the Anthropic
// invoice stays the source of truth. Update this table when prices change
// or when a new model is configured in AI_MODEL_DEFAULT / AI_MODEL_FAST.

/** US dollars per million tokens, by kind of token. */
export type ModelPrice = {
  input: number
  output: number
  /** 5-minute prompt cache write (1.25x input). */
  cacheWrite: number
  /** Prompt cache hit (0.05x input on Opus 5.5 / Sonnet 5.5, 0.1x on Haiku 5.5). */
  cacheRead: number
}

/** Token counts of one reply, as the Messages API reports them. */
export type TokenUsage = {
  inputTokens: number
  outputTokens: number
  cacheCreationInputTokens: number
  cacheReadInputTokens: number
}

export const MODEL_PRICES_USD_PER_MTOK: Readonly<Record<string, ModelPrice>> = {
  'claude-opus-5-5': { input: 4, output: 20, cacheWrite: 5, cacheRead: 0.2 },
  'claude-sonnet-5-5': { input: 2, output: 10, cacheWrite: 2.5, cacheRead: 0.1 },
  // Haiku 5.5 prices for prompts up to 100,000 tokens (higher above that).
  'claude-haiku-5-5': { input: 0.1, output: 0.5, cacheWrite: 0.125, cacheRead: 0.01 },
  // Server-side refusal fallbacks may answer with these previous models.
  'claude-opus-5': { input: 5, output: 25, cacheWrite: 6.25, cacheRead: 0.5 },
  'claude-opus-4-8': { input: 5, output: 25, cacheWrite: 6.25, cacheRead: 0.5 },
  'claude-sonnet-5': { input: 2, output: 10, cacheWrite: 2.5, cacheRead: 0.2 },
}

/**
 * Prices used for a model missing from the table: the most expensive row, so
 * an unknown model is over-estimated rather than shown as free.
 */
const FALLBACK_PRICE: ModelPrice = { input: 5, output: 25, cacheWrite: 6.25, cacheRead: 0.5 }

/** Looks a model up, also matching dated or suffixed ids (e.g. "-fast"). */
export function priceForModel(model: string): ModelPrice {
  const exact = MODEL_PRICES_USD_PER_MTOK[model]
  if (exact) return exact
  const prefixMatch = Object.keys(MODEL_PRICES_USD_PER_MTOK)
    .filter((knownModel) => model.startsWith(knownModel))
    .sort((left, right) => right.length - left.length)[0]
  return prefixMatch ? (MODEL_PRICES_USD_PER_MTOK[prefixMatch] as ModelPrice) : FALLBACK_PRICE
}

/**
 * Estimated cost of one reply in millionths of a dollar (micro-USD), rounded
 * up. Integer micro-dollars avoid floating point drift when summing.
 * Price per million tokens x tokens / 1e6 USD = price x tokens micro-USD.
 */
export function estimateCostMicroUsd(model: string, usage: TokenUsage): number {
  const price = priceForModel(model)
  const microUsd =
    price.input * usage.inputTokens +
    price.output * usage.outputTokens +
    price.cacheWrite * usage.cacheCreationInputTokens +
    price.cacheRead * usage.cacheReadInputTokens
  return Math.ceil(microUsd)
}

/** Tokens that count against a monthly quota: everything sent and generated. */
export function quotaTokens(usage: TokenUsage): number {
  return (
    usage.inputTokens +
    usage.outputTokens +
    usage.cacheCreationInputTokens +
    usage.cacheReadInputTokens
  )
}
