// The Lokkstep billing catalog as the code knows it: the Stripe price
// lookup keys the app sells, plan rules (seats, trial), and labels shared by
// the gateway and the seed script (scripts/stripe-seed.ts).
//
// Prices are found in Stripe by lookup_key, never by hard-coded price Id, so
// a price can be replaced in the Dashboard (new amount, new currency) by
// moving its lookup key to the new price, without a code change.
//
// Plans (USD, per seat; quantity = number of seats):
//   Free      $0, no Stripe price: what a user has without a subscription
//   Pro       $40 / seat / month, monthly only, 30-day free trial
//   Business  $90 / seat / month monthly, or $960 / seat / year ($80 a month)
//   Max       $220 / seat / month monthly, or $2,400 / seat / year ($200 a month)
// Plus one one-time product, "Lokkstep Setup (TEST)", whose amount is a
// placeholder that is not decided yet.

/** Recurring plans: one Stripe Product per plan, monthly and yearly Prices. */
export const SUBSCRIPTION_LOOKUP_KEYS = [
  'lokkstep_pro_monthly',
  'lokkstep_business_monthly',
  'lokkstep_business_yearly',
  'lokkstep_max_monthly',
  'lokkstep_max_yearly',
] as const

/** One-time products bought through Checkout in payment mode. */
export const ONE_TIME_LOOKUP_KEYS = ['lokkstep_setup_once'] as const

/**
 * Every lookup key a user may check out. POST /billing/checkout refuses any
 * other key, so a client cannot buy an arbitrary price of the Stripe account.
 * Stripe's prices.list accepts at most 10 lookup keys per call.
 */
export const CATALOG_LOOKUP_KEYS: readonly string[] = [
  ...SUBSCRIPTION_LOOKUP_KEYS,
  ...ONE_TIME_LOOKUP_KEYS,
]

/**
 * Free trial length per price, in days. Only Pro has one. A trial is only
 * granted to users who never had a subscription, so cancelling and
 * re-subscribing does not give a new free month.
 */
export const TRIAL_PERIOD_DAYS_BY_LOOKUP_KEY: Readonly<Record<string, number>> = {
  lokkstep_pro_monthly: 30,
}

/** Seats a subscription starts with when the client does not say. */
export const DEFAULT_SEATS = 1
/**
 * Most seats one subscription can have through self-service Checkout.
 * Larger teams are rare enough to be handled by hand.
 */
export const MAX_SEATS = 999

/**
 * Label attached to every Checkout Session (integration_identifier), so this
 * checkout flow can be told apart from others in the Stripe Dashboard.
 * The 8-letter suffix is random and fixed: keep it stable so the statistics
 * of the flow stay together; use a new suffix for a new flow.
 */
export const CHECKOUT_INTEGRATION_IDENTIFIER = 'lokkstep-app-billing-awpewxls'

/** Metadata key holding the FusionAuth user Id on Stripe objects we create. */
export const FUSIONAUTH_USER_ID_METADATA_KEY = 'fusionauth_user_id'
/** Metadata key holding the bought lookup key on Checkout Sessions. */
export const LOOKUP_KEY_METADATA_KEY = 'lookup_key'
