// Handles Stripe webhooks: the ONLY place where subscriptions and purchases
// are recorded as paid, changed or ended.
//
// Flow for every request:
//   1. verify the Stripe-Signature header against the exact raw body with
//      the endpoint's signing secret (STRIPE_WEBHOOK_SECRET); refuse with
//      400 when it does not match, so forged requests change nothing;
//   2. ignore event types this integration does not act on;
//   3. record the event Id and apply its effect in one database transaction
//      (processWebhookEventOnce), so a redelivered event is applied once;
//   4. answer 2xx. Any thrown error answers 5xx and Stripe retries later.
//
// Subscriptions are always re-read from Stripe instead of trusting the event
// payload: events can arrive out of order, and the latest state from the API
// makes every handler converge to the truth whatever the order.
import {
  BadRequestException,
  Inject,
  Injectable,
  Logger,
  ServiceUnavailableException,
} from '@nestjs/common'
import Stripe from 'stripe'
import { type BillingConfig, billingConfig } from '../config/billing.config.js'
import { FUSIONAUTH_USER_ID_METADATA_KEY, LOOKUP_KEY_METADATA_KEY } from './billing-catalog.js'
import { BILLING_NOT_CONFIGURED_MESSAGE } from './billing-configured.guard.js'
import { BillingDatabase } from './database/billing-database.js'
import type {
  BillingStore,
  PurchaseStatus,
  WebhookProcessingResult,
} from './database/billing-store.js'
import { STRIPE_CLIENT } from './stripe-client.js'

/**
 * Event types this integration acts on. Subscribe the webhook endpoint to
 * exactly these in the Dashboard (BILLING.md lists them); others are
 * acknowledged and ignored.
 */
export const HANDLED_EVENT_TYPES = new Set<string>([
  // Checkout: fulfil one-time purchases, link new subscriptions.
  'checkout.session.completed',
  'checkout.session.async_payment_succeeded',
  'checkout.session.async_payment_failed',
  'checkout.session.expired',
  // Subscription lifecycle: renewals, plan changes, cancellations.
  'customer.subscription.created',
  'customer.subscription.updated',
  'customer.subscription.deleted',
  'customer.subscription.paused',
  'customer.subscription.resumed',
  'invoice.paid',
  'invoice.payment_failed',
  // Money taken back after the fact.
  'charge.refunded',
  'charge.dispute.created',
  'radar.early_fraud_warning.created',
])

/** Purchase states that a late "still processing" event must not overwrite. */
const SETTLED_PURCHASE_STATUSES = new Set<PurchaseStatus>(['paid', 'refunded', 'disputed'])

/** Id of a Stripe object field that may be expanded or not. */
function objectId(value: string | { id: string } | null | undefined): string | null {
  if (!value) return null
  return typeof value === 'string' ? value : value.id
}

/** Lets a webhook request end in a specific HTTP status from the controller. */
export class InvalidWebhookSignatureError extends BadRequestException {}

@Injectable()
export class BillingWebhookService {
  private readonly logger = new Logger(BillingWebhookService.name)

  constructor(
    @Inject(STRIPE_CLIENT) private readonly stripeClient: Stripe | null,
    @Inject(billingConfig.KEY) private readonly config: BillingConfig,
    private readonly database: BillingDatabase,
  ) {}

  /**
   * Verifies and processes one webhook delivery. `rawBody` must be the
   * bytes exactly as received: re-serialised JSON would break the signature.
   */
  async handleDelivery(
    rawBody: Buffer | undefined,
    signatureHeader: string | undefined,
  ): Promise<WebhookProcessingResult | 'ignored'> {
    const stripe = this.stripeClient
    const store = this.database.store
    const signingSecret = this.config.stripeWebhookSecret
    if (!stripe || !store || !signingSecret) {
      // 503 makes Stripe retry later, once the server is configured.
      throw new ServiceUnavailableException(BILLING_NOT_CONFIGURED_MESSAGE)
    }
    if (!rawBody || !signatureHeader) {
      throw new InvalidWebhookSignatureError('Missing body or Stripe-Signature header.')
    }

    let event: Stripe.Event
    try {
      // The async variant works on every runtime: under Bun the SDK uses
      // Web Crypto, which has no synchronous HMAC.
      event = await stripe.webhooks.constructEventAsync(rawBody, signatureHeader, signingSecret)
    } catch {
      // Do not echo details: a caller probing the endpoint learns nothing.
      this.logger.warn('Refused a webhook with an invalid signature.')
      throw new InvalidWebhookSignatureError('Invalid Stripe signature.')
    }

    if (!HANDLED_EVENT_TYPES.has(event.type)) return 'ignored'

    const result = await store.processWebhookEventOnce(event.id, event.type, (transactionStore) =>
      this.applyEvent(stripe, transactionStore, event),
    )
    if (result === 'duplicate') {
      this.logger.log(`Event ${event.id} (${event.type}) was already processed; skipped.`)
    }
    return result
  }

  /** Dispatches one verified, not yet processed event to its handler. */
  private async applyEvent(
    stripe: Stripe,
    store: BillingStore,
    event: Stripe.Event,
  ): Promise<void> {
    switch (event.type) {
      case 'checkout.session.completed':
      case 'checkout.session.async_payment_succeeded':
      case 'checkout.session.async_payment_failed':
      case 'checkout.session.expired':
        await this.applyCheckoutSession(stripe, store, event.type, event.data.object)
        return
      case 'customer.subscription.created':
      case 'customer.subscription.updated':
      case 'customer.subscription.deleted':
      case 'customer.subscription.paused':
      case 'customer.subscription.resumed':
        await this.syncSubscription(stripe, store, event.data.object.id)
        return
      case 'invoice.paid':
      case 'invoice.payment_failed': {
        // Since the 2025 API versions the subscription of an invoice is
        // found under parent.subscription_details.
        const subscriptionId = objectId(
          event.data.object.parent?.subscription_details?.subscription,
        )
        if (subscriptionId) await this.syncSubscription(stripe, store, subscriptionId)
        return
      }
      case 'charge.refunded': {
        const charge = event.data.object
        const paymentIntentId = objectId(charge.payment_intent)
        // Only a full refund ends the purchase; partial refunds keep it paid.
        if (paymentIntentId && charge.refunded) {
          await store.updatePurchaseByPaymentIntentId(paymentIntentId, { status: 'refunded' })
        }
        this.logger.warn(`Charge ${charge.id} refunded (full: ${charge.refunded}).`)
        return
      }
      case 'charge.dispute.created': {
        const dispute = event.data.object
        const paymentIntentId = objectId(dispute.payment_intent)
        if (paymentIntentId) {
          await store.updatePurchaseByPaymentIntentId(paymentIntentId, { status: 'disputed' })
        }
        // Disputes need a human answer in the Dashboard before the deadline.
        this.logger.warn(
          `Dispute ${dispute.id} opened (reason: ${dispute.reason}). Respond in the Dashboard.`,
        )
        return
      }
      case 'radar.early_fraud_warning.created':
        // A fraud warning usually precedes a dispute: someone should review
        // and consider refunding before it turns into a chargeback.
        this.logger.warn(`Early fraud warning ${event.data.object.id}: review it in the Dashboard.`)
        return
      default:
        return
    }
  }

  /**
   * Checkout outcome. Subscription Checkouts only link the new
   * subscription (its lifecycle comes from subscription events). Payment
   * Checkouts fulfil the purchase, but only when payment_status says the
   * money arrived: with delayed methods (bank debits) `completed` comes
   * while still unpaid and `async_payment_succeeded` follows later.
   */
  private async applyCheckoutSession(
    stripe: Stripe,
    store: BillingStore,
    eventType: string,
    session: Stripe.Checkout.Session,
  ): Promise<void> {
    if (session.mode === 'subscription') {
      const subscriptionId = objectId(session.subscription)
      const succeeded =
        eventType === 'checkout.session.completed' ||
        eventType === 'checkout.session.async_payment_succeeded'
      if (subscriptionId && succeeded) await this.syncSubscription(stripe, store, subscriptionId)
      return
    }
    if (session.mode !== 'payment') return

    let status: PurchaseStatus
    switch (eventType) {
      case 'checkout.session.completed':
        status = session.payment_status === 'unpaid' ? 'processing' : 'paid'
        break
      case 'checkout.session.async_payment_succeeded':
        status = 'paid'
        break
      case 'checkout.session.async_payment_failed':
        status = 'failed'
        break
      default:
        status = 'expired'
    }

    const existing = await store.findPurchaseBySessionId(session.id)
    if (!existing) {
      // The row is normally created with the session; recreate it if the
      // session was made elsewhere (e.g. by hand in the Dashboard).
      const stripeCustomerId = objectId(session.customer)
      const owner = stripeCustomerId ? await store.findCustomerByStripeId(stripeCustomerId) : null
      // Metadata is only a fallback when the local customer link is missing.
      const fusionAuthUserId =
        owner?.fusionAuthUserId ?? session.metadata?.[FUSIONAUTH_USER_ID_METADATA_KEY]
      const lookupKey = session.metadata?.[LOOKUP_KEY_METADATA_KEY]
      if (!stripeCustomerId || !fusionAuthUserId || !lookupKey) {
        this.logger.warn(`Checkout ${session.id} cannot be tied to a Lokkstep user; ignored.`)
        return
      }
      await store.insertPurchase({
        checkoutSessionId: session.id,
        fusionAuthUserId,
        stripeCustomerId,
        productLookupKey: lookupKey,
        stripePriceId: null,
        stripePaymentIntentId: null,
        status: 'pending',
        amountTotal: null,
        currency: null,
      })
    } else if (status === 'processing' && SETTLED_PURCHASE_STATUSES.has(existing.status)) {
      // Events can arrive out of order: never move a paid purchase back.
      return
    }

    await store.updatePurchase(session.id, {
      status,
      stripePaymentIntentId: objectId(session.payment_intent),
      amountTotal: session.amount_total ?? null,
      currency: session.currency ?? null,
    })
  }

  /** Reads the subscription from Stripe and stores its current state. */
  private async syncSubscription(
    stripe: Stripe,
    store: BillingStore,
    subscriptionId: string,
  ): Promise<void> {
    const subscription = await stripe.subscriptions.retrieve(subscriptionId)
    const stripeCustomerId = objectId(subscription.customer)
    if (!stripeCustomerId) return

    // Map through our own customer table first; metadata only as fallback.
    const owner = await store.findCustomerByStripeId(stripeCustomerId)
    const fusionAuthUserId =
      owner?.fusionAuthUserId ?? subscription.metadata?.[FUSIONAUTH_USER_ID_METADATA_KEY]
    if (!fusionAuthUserId) {
      this.logger.warn(`Subscription ${subscription.id} has no Lokkstep user; ignored.`)
      return
    }

    // Lokkstep subscriptions have one item (one plan). The billing period
    // lives on the item since the 2025 API versions.
    const item = subscription.items.data[0]
    await store.upsertSubscription({
      stripeSubscriptionId: subscription.id,
      fusionAuthUserId,
      stripeCustomerId,
      status: subscription.status,
      priceLookupKey: item?.price.lookup_key ?? null,
      stripePriceId: item?.price.id ?? null,
      // Billed per seat: the item's quantity is the number of seats.
      seats: item?.quantity ?? 1,
      currentPeriodEnd: item ? new Date(item.current_period_end * 1000) : null,
      // The portal can schedule the end either way: "at period end" or at a
      // given date (cancel_at). Both mean "will not renew".
      cancelAtPeriodEnd: subscription.cancel_at_period_end || subscription.cancel_at !== null,
    })
  }
}
