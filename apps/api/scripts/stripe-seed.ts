// Creates the Lokkstep billing catalog in a Stripe sandbox.
//
//   bun run stripe:seed       (from apps/api; Bun loads apps/api/.env)
//
// Idempotent: products have fixed Ids and prices are found by lookup_key,
// so running it again creates nothing new. It never changes or archives
// existing objects; to change a price, create a new one in the Dashboard and
// move the lookup key to it ("transfer lookup key"), then run it again.
//
// Plans are billed per seat in USD (see src/billing/billing-catalog.ts).
// "Lokkstep Setup (TEST)" is the only placeholder: its amount is not
// decided, and because of it the script refuses to run with a live key.
//
// Stripe Tax: products get tax code txcd_10000000 and prices
// tax_behavior "exclusive" (tax added on top of the shown amount), the same
// defaults as the sandbox Tax Settings. Override with STRIPE_SEED_TAX_CODE
// (pick from https://docs.stripe.com/tax/tax-codes) and
// STRIPE_SEED_TAX_BEHAVIOR ("exclusive" or "inclusive"). See BILLING.md.
import Stripe from 'stripe'
import {
  CHECKOUT_INTEGRATION_IDENTIFIER,
  ONE_TIME_LOOKUP_KEYS,
  SUBSCRIPTION_LOOKUP_KEYS,
} from '../src/billing/billing-catalog.js'
import { STRIPE_API_VERSION } from '../src/billing/stripe-client.js'

/** Marker on the placeholder one-time product, whose amount is not decided. */
const PLACEHOLDER_MARKER = 'TEST - placeholder price, not decided'
/** Default product tax code (also the sandbox's preset tax code). */
const DEFAULT_TAX_CODE = 'txcd_10000000'

type SeedPrice = {
  lookupKey: string
  /** Amount per seat (or per unit) in cents. */
  unitAmount: number
  /** Recurring interval, or null for a one-time price. */
  interval: 'month' | 'year' | null
  /** Human label for the nickname, e.g. "$80 / seat / month, billed yearly". */
  label: string
  /** True when the amount is not decided yet. */
  placeholder?: boolean
}

type SeedProduct = {
  /** Fixed Stripe product Id, so re-runs find the product again. */
  id: string
  name: string
  description: string
  prices: SeedPrice[]
}

const [proMonthly, businessMonthly, businessYearly, maxMonthly, maxYearly] =
  SUBSCRIPTION_LOOKUP_KEYS
const [setupOnce] = ONE_TIME_LOOKUP_KEYS

/**
 * One Product per plan (Stripe shows the product name on each invoice line,
 * so plans must not share a product); monthly and yearly are two Prices of
 * the same product. Recurring amounts are per seat: the subscription
 * quantity is the number of seats.
 */
const CATALOG: SeedProduct[] = [
  {
    id: 'lokkstep_pro',
    name: 'Lokkstep Pro',
    description: 'Lokkstep Pro, billed per seat. 30-day free trial.',
    prices: [
      { lookupKey: proMonthly, unitAmount: 4_000, interval: 'month', label: '$40 / seat / month' },
    ],
  },
  {
    id: 'lokkstep_business',
    name: 'Lokkstep Business',
    description: 'Lokkstep Business, billed per seat.',
    prices: [
      {
        lookupKey: businessMonthly,
        unitAmount: 9_000,
        interval: 'month',
        label: '$90 / seat / month, billed monthly',
      },
      {
        lookupKey: businessYearly,
        unitAmount: 96_000,
        interval: 'year',
        label: '$960 / seat / year ($80 / seat / month), billed yearly',
      },
    ],
  },
  {
    id: 'lokkstep_max',
    name: 'Lokkstep Max',
    description: 'Lokkstep Max, billed per seat.',
    prices: [
      {
        lookupKey: maxMonthly,
        unitAmount: 22_000,
        interval: 'month',
        label: '$220 / seat / month, billed monthly',
      },
      {
        lookupKey: maxYearly,
        unitAmount: 240_000,
        interval: 'year',
        label: '$2,400 / seat / year ($200 / seat / month), billed yearly',
      },
    ],
  },
  {
    id: 'lokkstep_setup',
    name: 'Lokkstep Setup (TEST)',
    description: `${PLACEHOLDER_MARKER}. One-time setup.`,
    prices: [
      {
        lookupKey: setupOnce,
        unitAmount: 5_000,
        interval: null,
        label: PLACEHOLDER_MARKER,
        placeholder: true,
      },
    ],
  },
]

/** Writes one progress line (stdout, so the lint rule on console.log stays meaningful). */
function report(line: string): void {
  process.stdout.write(`${line}\n`)
}

function fail(message: string): never {
  console.error(message)
  process.exit(1)
}

const apiKey = process.env.STRIPE_API_KEY?.trim()
if (!apiKey) fail('STRIPE_API_KEY is not set. Put a sandbox key in apps/api/.env (see BILLING.md).')
// The Setup product's amount is a placeholder: it must never reach a live account.
if (/^(sk|rk)_live_/.test(apiKey)) fail('Refusing to seed with a LIVE key: use a sandbox key.')

/** All plan amounts are in US dollars. */
const CURRENCY = 'usd'
const taxCode = process.env.STRIPE_SEED_TAX_CODE?.trim() || DEFAULT_TAX_CODE
const taxBehavior = process.env.STRIPE_SEED_TAX_BEHAVIOR?.trim() || 'exclusive'
if (taxBehavior !== 'exclusive' && taxBehavior !== 'inclusive') {
  fail('STRIPE_SEED_TAX_BEHAVIOR must be "exclusive" or "inclusive" when set.')
}

const stripe = new Stripe(apiKey, { apiVersion: STRIPE_API_VERSION })

/** Returns the product with this Id, creating it when it does not exist. */
async function ensureProduct(product: SeedProduct): Promise<void> {
  try {
    await stripe.products.retrieve(product.id)
    report(`product ${product.id}: exists, left unchanged`)
    return
  } catch (error) {
    if (!(error instanceof Stripe.errors.StripeError) || error.statusCode !== 404) throw error
  }
  await stripe.products.create({
    id: product.id,
    name: product.name,
    description: product.description,
    tax_code: taxCode,
    metadata: {
      seeded_by: 'apps/api/scripts/stripe-seed.ts',
      placeholder: String(product.prices.some((price) => price.placeholder === true)),
    },
  })
  report(`product ${product.id}: created`)
}

/** Creates the price unless an active price already holds its lookup key. */
async function ensurePrice(productId: string, price: SeedPrice): Promise<void> {
  const existing = await stripe.prices.list({ lookup_keys: [price.lookupKey], limit: 1 })
  if (existing.data.length > 0) {
    report(`price ${price.lookupKey}: exists (${existing.data[0]?.id}), left unchanged`)
    return
  }
  const created = await stripe.prices.create({
    product: productId,
    currency: CURRENCY,
    unit_amount: price.unitAmount,
    lookup_key: price.lookupKey,
    nickname: `${price.lookupKey}: ${price.label}`,
    tax_behavior: taxBehavior,
    recurring: price.interval ? { interval: price.interval, usage_type: 'licensed' } : undefined,
    metadata: { placeholder: String(price.placeholder === true) },
  })
  report(`price ${price.lookupKey}: created (${created.id})`)
}

try {
  for (const product of CATALOG) {
    await ensureProduct(product)
    for (const price of product.prices) await ensurePrice(product.id, price)
  }
  report(`Done. Checkout sessions are tagged "${CHECKOUT_INTEGRATION_IDENTIFIER}".`)
} catch (error) {
  // Stripe error messages never contain the API key.
  fail(`Seeding failed: ${(error as Error).message}`)
}
