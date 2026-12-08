// What a signed-in user can do with billing: see the plans, see what they
// have, start a Stripe Checkout, open the Stripe Customer Portal.
//
// Nothing here grants access to anything. The success page of Checkout is
// only a "thank you"; subscriptions and purchases are recorded by the webhook
// handler (billing-webhook.service.ts) when Stripe confirms the payment.
import {
  BadGatewayException,
  BadRequestException,
  ConflictException,
  Inject,
  Injectable,
  Logger,
  NotFoundException,
  ServiceUnavailableException,
} from '@nestjs/common'
import Stripe from 'stripe'
import type { AuthenticatedUser } from '../auth/authenticated-user.js'
import { type BillingConfig, billingConfig } from '../config/billing.config.js'
import type { BillingOverviewDto, PlanDto, RedirectUrlDto } from './billing.dto.js'
import {
  CATALOG_LOOKUP_KEYS,
  CHECKOUT_INTEGRATION_IDENTIFIER,
  DEFAULT_SEATS,
  FUSIONAUTH_USER_ID_METADATA_KEY,
  LOOKUP_KEY_METADATA_KEY,
  MAX_SEATS,
  TRIAL_PERIOD_DAYS_BY_LOOKUP_KEY,
} from './billing-catalog.js'
import { BILLING_NOT_CONFIGURED_MESSAGE } from './billing-configured.guard.js'
import { BillingDatabase } from './database/billing-database.js'
import type { BillingStore, CustomerRecord, SubscriptionRecord } from './database/billing-store.js'
import { STRIPE_CLIENT } from './stripe-client.js'

/** How long the plan list is reused before asking Stripe again. */
export const PLANS_CACHE_TTL_MS = 60_000

/**
 * Subscription statuses that still count as "has a subscription": a second
 * subscription must not be started while one of these exists; plan changes
 * go through the Customer Portal instead.
 */
const LIVE_SUBSCRIPTION_STATUSES = new Set([
  'active',
  'trialing',
  'past_due',
  'unpaid',
  'paused',
  'incomplete',
])

/** Turns a Stripe Price (with its product expanded) into the public plan shape. */
function toPlan(price: Stripe.Price): PlanDto | null {
  const product = price.product
  // Without the expanded, active product there is nothing sensible to show.
  if (typeof product === 'string' || product.deleted || !product.active) return null
  if (!price.lookup_key) return null
  return {
    lookupKey: price.lookup_key,
    productId: product.id,
    productName: product.name,
    description: product.description ?? null,
    unitAmount: price.unit_amount ?? null,
    currency: price.currency,
    type: price.type === 'recurring' ? 'recurring' : 'one_time',
    interval: price.recurring?.interval ?? null,
    intervalCount: price.recurring?.interval_count ?? null,
    taxBehavior: price.tax_behavior ?? null,
    trialPeriodDays: TRIAL_PERIOD_DAYS_BY_LOOKUP_KEY[price.lookup_key] ?? 0,
  }
}

/** Order of plans in the list: the catalog order, so the UI is stable. */
function catalogPosition(plan: PlanDto): number {
  return CATALOG_LOOKUP_KEYS.indexOf(plan.lookupKey)
}

/**
 * Picks the subscription to show: the most recently updated one that is
 * still live, else null (ended subscriptions are history, not "current").
 */
export function pickCurrentSubscription(
  subscriptions: SubscriptionRecord[],
): SubscriptionRecord | null {
  return (
    subscriptions.find((subscription) => LIVE_SUBSCRIPTION_STATUSES.has(subscription.status)) ??
    null
  )
}

/** Logs a Stripe failure without any secret and answers 502 to the client. */
function stripeFailure(logger: Logger, action: string, error: unknown): BadGatewayException {
  if (error instanceof Stripe.errors.StripeError) {
    // type/code/requestId identify the failure in the Stripe Dashboard logs;
    // the message never contains the API key.
    logger.error(
      `Stripe refused to ${action}: ${error.type} ${error.code ?? ''} (request ${error.requestId ?? 'n/a'}) ${error.message}`,
    )
  } else {
    logger.error(`Could not ${action}: ${(error as Error)?.name ?? 'unknown error'}`)
  }
  return new BadGatewayException('The payment provider could not complete the request. Try again.')
}

@Injectable()
export class BillingService {
  private readonly logger = new Logger(BillingService.name)
  /** Last plan list read from Stripe and when it stops being fresh. */
  private plansCache: { plans: PlanDto[]; expiresAt: number } | null = null

  constructor(
    @Inject(STRIPE_CLIENT) private readonly stripeClient: Stripe | null,
    @Inject(billingConfig.KEY) private readonly config: BillingConfig,
    private readonly database: BillingDatabase,
  ) {}

  /** The Stripe client; routes are guarded, so null here means a wiring bug. */
  private get stripe(): Stripe {
    if (!this.stripeClient) throw new ServiceUnavailableException(BILLING_NOT_CONFIGURED_MESSAGE)
    return this.stripeClient
  }

  private get store(): BillingStore {
    if (!this.database.store) throw new ServiceUnavailableException(BILLING_NOT_CONFIGURED_MESSAGE)
    return this.database.store
  }

  /**
   * Active catalog prices found by lookup key, with their products. Cached
   * for PLANS_CACHE_TTL_MS so page loads do not each call Stripe.
   */
  async listPlans(): Promise<PlanDto[]> {
    const now = Date.now()
    if (this.plansCache && this.plansCache.expiresAt > now) return this.plansCache.plans

    let prices: Stripe.ApiList<Stripe.Price>
    try {
      prices = await this.stripe.prices.list({
        lookup_keys: [...CATALOG_LOOKUP_KEYS],
        active: true,
        expand: ['data.product'],
        limit: 100,
      })
    } catch (error) {
      throw stripeFailure(this.logger, 'list prices', error)
    }

    const plans = prices.data
      .map(toPlan)
      .filter((plan): plan is PlanDto => plan !== null)
      .sort((left, right) => catalogPosition(left) - catalogPosition(right))
    this.plansCache = { plans, expiresAt: now + PLANS_CACHE_TTL_MS }
    return plans
  }

  /** Current subscription and purchases of the user, from the local tables. */
  async getOverview(user: AuthenticatedUser): Promise<BillingOverviewDto> {
    const [customer, subscriptions, purchases] = await Promise.all([
      this.store.findCustomerByUserId(user.id),
      this.store.findSubscriptionsByUserId(user.id),
      this.store.findPurchasesByUserId(user.id),
    ])
    const current = pickCurrentSubscription(subscriptions)
    return {
      hasBillingAccount: customer !== null,
      subscription: current
        ? {
            status: current.status,
            priceLookupKey: current.priceLookupKey,
            seats: current.seats,
            currentPeriodEnd: current.currentPeriodEnd?.toISOString() ?? null,
            cancelAtPeriodEnd: current.cancelAtPeriodEnd,
          }
        : null,
      purchases: purchases.map((purchase) => ({
        productLookupKey: purchase.productLookupKey,
        status: purchase.status,
        amountTotal: purchase.amountTotal,
        currency: purchase.currency,
        createdAt: purchase.createdAt?.toISOString() ?? null,
      })),
    }
  }

  /**
   * Returns the user's Stripe customer, creating it on first use. The
   * customer carries the user's e-mail (from the verified token) and the
   * FusionAuth user Id in metadata; the link is stored locally so webhooks
   * map Stripe customers back to users without trusting metadata.
   */
  async getOrCreateCustomer(user: AuthenticatedUser): Promise<CustomerRecord> {
    const existing = await this.store.findCustomerByUserId(user.id)
    if (existing) {
      if (await this.isCustomerLive(existing.stripeCustomerId)) return existing
      // The customer was deleted in Stripe (by hand in the Dashboard, for
      // example): forget the stale link and create a new customer below.
      this.logger.warn(`Stripe customer of user ${user.id} was deleted; creating a new one.`)
      await this.store.deleteCustomer(user.id)
    }

    let customer: Stripe.Customer
    try {
      customer = await this.stripe.customers.create(
        {
          email: user.email ?? undefined,
          metadata: { [FUSIONAUTH_USER_ID_METADATA_KEY]: user.id },
        },
        // Same key for the same user: a double click or a retry within
        // Stripe's 24 h idempotency window returns the same customer
        // instead of creating a duplicate. The replaced customer's Id is
        // part of the key, otherwise replacing a deleted customer would
        // replay the old answer (the deleted customer) for 24 hours.
        {
          idempotencyKey: `lokkstep-customer-${user.id}-${existing?.stripeCustomerId ?? 'first'}`,
        },
      )
    } catch (error) {
      throw stripeFailure(this.logger, 'create a customer', error)
    }
    return this.store.insertCustomer({
      fusionAuthUserId: user.id,
      stripeCustomerId: customer.id,
      email: user.email,
    })
  }

  /** False when Stripe says the customer was deleted or does not exist. */
  private async isCustomerLive(stripeCustomerId: string): Promise<boolean> {
    try {
      const customer = await this.stripe.customers.retrieve(stripeCustomerId)
      return !customer.deleted
    } catch (error) {
      if (error instanceof Stripe.errors.StripeError && error.statusCode === 404) return false
      throw stripeFailure(this.logger, 'read a customer', error)
    }
  }

  /**
   * Starts a Stripe Checkout for one catalog price and returns its URL.
   * Recurring prices open a subscription Checkout billed per seat (the
   * quantity), one-time prices a payment Checkout. Stripe Tax is enabled;
   * it only adds tax where the account has an active registration (see
   * BILLING.md).
   */
  async createCheckout(
    user: AuthenticatedUser,
    lookupKey: string,
    seats: number = DEFAULT_SEATS,
  ): Promise<RedirectUrlDto> {
    if (!CATALOG_LOOKUP_KEYS.includes(lookupKey)) {
      throw new BadRequestException(`Unknown plan "${lookupKey}".`)
    }

    let price: Stripe.Price | undefined
    try {
      const prices = await this.stripe.prices.list({
        lookup_keys: [lookupKey],
        active: true,
        limit: 1,
      })
      price = prices.data[0]
    } catch (error) {
      throw stripeFailure(this.logger, 'look up a price', error)
    }
    if (!price) throw new NotFoundException(`No active price with lookup key "${lookupKey}".`)

    const mode: Stripe.Checkout.SessionCreateParams.Mode =
      price.type === 'recurring' ? 'subscription' : 'payment'

    // Past subscriptions decide both "already subscribed" and "trial used".
    const pastSubscriptions =
      mode === 'subscription' ? await this.store.findSubscriptionsByUserId(user.id) : []
    if (pickCurrentSubscription(pastSubscriptions)) {
      throw new ConflictException(
        'You already have a subscription. Use "Manage billing" to change seats, plan or cancel.',
      )
    }
    // The free trial is for a first subscription only, so cancelling and
    // subscribing again does not restart it.
    const trialPeriodDays =
      pastSubscriptions.length === 0 ? (TRIAL_PERIOD_DAYS_BY_LOOKUP_KEY[lookupKey] ?? 0) : 0

    const customer = await this.getOrCreateCustomer(user)
    const billingPageUrl = `${this.config.appUrl}/settings/billing`
    const metadata = {
      [FUSIONAUTH_USER_ID_METADATA_KEY]: user.id,
      [LOOKUP_KEY_METADATA_KEY]: lookupKey,
    }

    let session: Stripe.Checkout.Session
    try {
      session = await this.stripe.checkout.sessions.create({
        mode,
        customer: customer.stripeCustomerId,
        client_reference_id: user.id,
        // Subscriptions are billed per seat: the quantity is the number of
        // seats, which the customer can still adjust on the Checkout page
        // (and later in the Customer Portal). One-time products: one unit.
        line_items: [
          mode === 'subscription'
            ? {
                price: price.id,
                quantity: seats,
                adjustable_quantity: { enabled: true, minimum: 1, maximum: MAX_SEATS },
              }
            : { price: price.id, quantity: 1 },
        ],
        // payment_method_types is deliberately NOT set: Stripe then offers
        // every payment method enabled in the Dashboard that fits the
        // customer (dynamic payment methods).
        //
        // Stripe Tax. The customer already exists, so Checkout would use its
        // saved address (none on first purchase). Requiring the billing
        // address and saving it on the customer gives Stripe Tax a location
        // for this and every later invoice (renewals).
        automatic_tax: { enabled: true },
        billing_address_collection: 'required',
        customer_update: { address: 'auto', name: 'auto' },
        // Lets businesses enter a VAT/GST number so B2B reverse charge applies.
        tax_id_collection: { enabled: true },
        success_url: `${billingPageUrl}?checkout=success&session_id={CHECKOUT_SESSION_ID}`,
        cancel_url: `${billingPageUrl}?checkout=cancel`,
        metadata,
        ...(mode === 'subscription'
          ? {
              subscription_data: {
                metadata,
                ...(trialPeriodDays > 0 ? { trial_period_days: trialPeriodDays } : {}),
              },
            }
          : { payment_intent_data: { metadata } }),
        integration_identifier: CHECKOUT_INTEGRATION_IDENTIFIER,
      })
    } catch (error) {
      throw stripeFailure(this.logger, 'create a Checkout Session', error)
    }
    if (!session.url) throw stripeFailure(this.logger, 'get a Checkout URL', new Error('no url'))

    // One-time purchases are listed as "pending" right away; the webhook
    // moves them to paid (or failed / expired). Subscriptions are only
    // recorded from Stripe's subscription events.
    if (mode === 'payment') {
      await this.store.insertPurchase({
        checkoutSessionId: session.id,
        fusionAuthUserId: user.id,
        stripeCustomerId: customer.stripeCustomerId,
        productLookupKey: lookupKey,
        stripePriceId: price.id,
        stripePaymentIntentId: null,
        status: 'pending',
        amountTotal: session.amount_total ?? null,
        currency: session.currency ?? null,
      })
    }
    return { url: session.url }
  }

  /**
   * Opens the Stripe Customer Portal (change plan, cancel, update payment
   * method, download invoices). The portal must be enabled once in the
   * Dashboard, see BILLING.md.
   */
  async createPortalSession(user: AuthenticatedUser): Promise<RedirectUrlDto> {
    const customer = await this.store.findCustomerByUserId(user.id)
    if (!customer) {
      throw new NotFoundException('No billing account yet: subscribe or buy something first.')
    }
    try {
      const session = await this.stripe.billingPortal.sessions.create({
        customer: customer.stripeCustomerId,
        return_url: `${this.config.appUrl}/settings/billing`,
      })
      return { url: session.url }
    } catch (error) {
      throw stripeFailure(this.logger, 'open the Customer Portal', error)
    }
  }
}
