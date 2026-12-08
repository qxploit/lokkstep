// What the billing code needs from storage, as an interface.
//
// The services depend on this interface instead of on Drizzle directly, so
// unit tests can run against an in-memory implementation without Postgres.
// The real implementation is DrizzleBillingStore (drizzle-billing-store.ts).

/** Link between a Lokkstep user and their Stripe customer. */
export type CustomerRecord = {
  fusionAuthUserId: string
  stripeCustomerId: string
  email: string | null
}

/** Local copy of a Stripe subscription. */
export type SubscriptionRecord = {
  stripeSubscriptionId: string
  fusionAuthUserId: string
  stripeCustomerId: string
  status: string
  priceLookupKey: string | null
  stripePriceId: string | null
  /** Number of seats (the subscription item's quantity). */
  seats: number
  currentPeriodEnd: Date | null
  cancelAtPeriodEnd: boolean
  updatedAt?: Date
}

/** Every state a one-time purchase can be in, see billing.schema.ts. */
export type PurchaseStatus =
  | 'pending'
  | 'processing'
  | 'paid'
  | 'failed'
  | 'expired'
  | 'refunded'
  | 'disputed'

/** Local copy of a one-time Checkout purchase. */
export type PurchaseRecord = {
  checkoutSessionId: string
  fusionAuthUserId: string
  stripeCustomerId: string
  productLookupKey: string
  stripePriceId: string | null
  stripePaymentIntentId: string | null
  status: PurchaseStatus
  amountTotal: number | null
  currency: string | null
  createdAt?: Date
}

/** Fields a webhook may change on an existing purchase. */
export type PurchaseUpdate = Partial<
  Pick<PurchaseRecord, 'status' | 'stripePaymentIntentId' | 'amountTotal' | 'currency'>
>

/** Result of handing a webhook event to processWebhookEventOnce(). */
export type WebhookProcessingResult = 'processed' | 'duplicate'

export interface BillingStore {
  findCustomerByUserId(fusionAuthUserId: string): Promise<CustomerRecord | null>
  findCustomerByStripeId(stripeCustomerId: string): Promise<CustomerRecord | null>
  /**
   * Saves the link unless this user already has one, and returns the link
   * that is stored afterwards (the existing one wins a race).
   */
  insertCustomer(customer: CustomerRecord): Promise<CustomerRecord>
  /** Forgets the user's Stripe customer link (used when Stripe deleted that customer). */
  deleteCustomer(fusionAuthUserId: string): Promise<void>

  /** Inserts or overwrites the subscription with the state read from Stripe. */
  upsertSubscription(subscription: SubscriptionRecord): Promise<void>
  /** Subscriptions of a user, most recently updated first. */
  findSubscriptionsByUserId(fusionAuthUserId: string): Promise<SubscriptionRecord[]>

  /** Inserts the purchase; does nothing when the session Id already exists. */
  insertPurchase(purchase: PurchaseRecord): Promise<void>
  findPurchaseBySessionId(checkoutSessionId: string): Promise<PurchaseRecord | null>
  updatePurchase(checkoutSessionId: string, update: PurchaseUpdate): Promise<void>
  updatePurchaseByPaymentIntentId(paymentIntentId: string, update: PurchaseUpdate): Promise<number>
  /** Purchases of a user, newest first. */
  findPurchasesByUserId(fusionAuthUserId: string): Promise<PurchaseRecord[]>

  /**
   * Runs `handler` at most once per Stripe event Id. The event Id is recorded
   * and the handler's writes are made in ONE transaction: if the handler
   * throws, nothing is kept (not even the Id), so Stripe's retry can process
   * the event again. A second delivery of an already processed event returns
   * 'duplicate' without calling the handler.
   */
  processWebhookEventOnce(
    eventId: string,
    eventType: string,
    handler: (transactionStore: BillingStore) => Promise<void>,
  ): Promise<WebhookProcessingResult>
}

/** Injection token of the BillingStore (null when DATABASE_URL is not set). */
export const BILLING_STORE = Symbol('BILLING_STORE')
