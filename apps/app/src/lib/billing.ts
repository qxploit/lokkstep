// Billing calls to the gateway (apps/api, /billing/*), plus the small pieces
// of plan logic the billing page needs (grouping prices into plans, yearly
// savings, money formatting).
//
// The browser never talks to Stripe's API: the gateway creates Checkout and
// Customer Portal sessions and this code only follows the returned URLs.
// Requests carry the httpOnly session cookie (credentials: 'include').
import { GATEWAY_URL } from './auth-config'

/** One purchasable price, as returned by GET /billing/plans. */
export type BillingPlanPrice = {
  lookupKey: string
  productId: string
  productName: string
  description: string | null
  /** Per seat for subscriptions, per unit for one-time products; in cents. */
  unitAmount: number | null
  currency: string
  type: 'recurring' | 'one_time'
  interval: 'day' | 'week' | 'month' | 'year' | null
  intervalCount: number | null
  taxBehavior: string | null
  trialPeriodDays: number
}

/** The current subscription, from GET /billing/me. */
export type BillingSubscription = {
  status: string
  priceLookupKey: string | null
  seats: number
  currentPeriodEnd: string | null
  cancelAtPeriodEnd: boolean
}

export type BillingPurchase = {
  productLookupKey: string
  status: 'pending' | 'processing' | 'paid' | 'failed' | 'expired' | 'refunded' | 'disputed'
  amountTotal: number | null
  currency: string | null
  createdAt: string | null
}

/** Body of GET /billing/me. */
export type BillingOverview = {
  hasBillingAccount: boolean
  subscription: BillingSubscription | null
  purchases: BillingPurchase[]
}

/** The gateway answered 503: no Stripe key or database on the server. */
export class BillingNotConfiguredError extends Error {
  constructor() {
    super('Billing is not configured yet.')
    this.name = 'BillingNotConfiguredError'
  }
}

/** Seats allowed per subscription; matches MAX_SEATS in the gateway. */
export const MAX_SEATS = 999

/** Calls the gateway and returns the JSON body, turning errors into messages. */
async function callBilling<T>(path: string, init: RequestInit = {}): Promise<T> {
  const response = await fetch(`${GATEWAY_URL}/billing${path}`, {
    ...init,
    credentials: 'include',
    headers: { Accept: 'application/json', 'Content-Type': 'application/json', ...init.headers },
  })
  if (response.status === 503) throw new BillingNotConfiguredError()
  if (!response.ok) {
    // Nest error bodies carry a human readable `message` (string or list).
    const body = (await response.json().catch(() => null)) as { message?: unknown } | null
    const message = Array.isArray(body?.message) ? body.message.join(' ') : body?.message
    throw new Error(
      typeof message === 'string' && message
        ? message
        : `The gateway answered HTTP ${response.status}.`,
    )
  }
  return (await response.json()) as T
}

export const fetchBillingPlans = () => callBilling<BillingPlanPrice[]>('/plans')
export const fetchBillingOverview = () => callBilling<BillingOverview>('/me')

/** Creates a Stripe Checkout Session and returns the URL to send the browser to. */
export async function createCheckoutUrl(lookupKey: string, seats: number): Promise<string> {
  const { url } = await callBilling<{ url: string }>('/checkout', {
    method: 'POST',
    body: JSON.stringify({ lookupKey, seats }),
  })
  return url
}

/** Creates a Stripe Customer Portal session and returns its URL. */
export async function createPortalUrl(): Promise<string> {
  const { url } = await callBilling<{ url: string }>('/portal', { method: 'POST' })
  return url
}

/** A subscription plan with its monthly and (optional) yearly price. */
export type SubscriptionPlan = {
  productId: string
  name: string
  description: string | null
  monthly: BillingPlanPrice | null
  yearly: BillingPlanPrice | null
}

/** Groups recurring prices by product, keeping the order the gateway sent. */
export function groupSubscriptionPlans(prices: BillingPlanPrice[]): SubscriptionPlan[] {
  const plans = new Map<string, SubscriptionPlan>()
  for (const price of prices) {
    if (price.type !== 'recurring') continue
    const plan = plans.get(price.productId) ?? {
      productId: price.productId,
      name: price.productName,
      description: price.description,
      monthly: null,
      yearly: null,
    }
    if (price.interval === 'month' && price.intervalCount === 1) plan.monthly = price
    if (price.interval === 'year' && price.intervalCount === 1) plan.yearly = price
    plans.set(price.productId, plan)
  }
  return [...plans.values()]
}

/**
 * How much cheaper yearly billing is than twelve monthly payments, as a
 * whole percentage (e.g. 11 for $960 instead of $1,080). Null when unknown.
 */
export function yearlySavingsPercent(plan: SubscriptionPlan): number | null {
  const monthly = plan.monthly?.unitAmount
  const yearly = plan.yearly?.unitAmount
  if (!monthly || yearly == null) return null
  const twelveMonths = monthly * 12
  return Math.round(((twelveMonths - yearly) / twelveMonths) * 100)
}

/** Formats an amount in the currency's smallest unit, e.g. 96000 usd -> "$960". */
export function formatMoney(amountInCents: number, currency: string): string {
  return new Intl.NumberFormat('en-US', {
    style: 'currency',
    currency: currency.toUpperCase(),
    // Whole amounts without ".00"; cents shown only when there are some.
    minimumFractionDigits: amountInCents % 100 === 0 ? 0 : 2,
  }).format(amountInCents / 100)
}

/** Formats an ISO date as e.g. "Jan 1, 2027". */
export function formatDate(isoDate: string): string {
  return new Date(isoDate).toLocaleDateString('en-US', {
    year: 'numeric',
    month: 'short',
    day: 'numeric',
  })
}
