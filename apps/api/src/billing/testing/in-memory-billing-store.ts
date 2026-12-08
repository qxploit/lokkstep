// In-memory BillingStore for unit tests: same contract as the Postgres
// store, including "all or nothing" webhook processing (a failing handler
// leaves no trace, not even the event Id). Not part of the production build.
import type {
  BillingStore,
  CustomerRecord,
  PurchaseRecord,
  PurchaseUpdate,
  SubscriptionRecord,
  WebhookProcessingResult,
} from '../database/billing-store.js'

type State = {
  customers: Map<string, CustomerRecord>
  subscriptions: Map<string, SubscriptionRecord>
  purchases: Map<string, PurchaseRecord>
  processedEventIds: Map<string, string>
}

function emptyState(): State {
  return {
    customers: new Map(),
    subscriptions: new Map(),
    purchases: new Map(),
    processedEventIds: new Map(),
  }
}

/** Deep enough copy to roll back: records are flat objects (Dates are not mutated). */
function copyState(state: State): State {
  const copyMap = <V extends object>(map: Map<string, V>) =>
    new Map([...map].map(([key, value]) => [key, { ...value }]))
  return {
    customers: copyMap(state.customers),
    subscriptions: copyMap(state.subscriptions),
    purchases: copyMap(state.purchases),
    processedEventIds: new Map(state.processedEventIds),
  }
}

export class InMemoryBillingStore implements BillingStore {
  state: State = emptyState()
  /** Monotonic clock so "most recent first" ordering is deterministic. */
  private tick = 0

  private nextDate(): Date {
    this.tick += 1
    return new Date(Date.UTC(2026, 0, 1) + this.tick * 1000)
  }

  async findCustomerByUserId(fusionAuthUserId: string): Promise<CustomerRecord | null> {
    return this.state.customers.get(fusionAuthUserId) ?? null
  }

  async findCustomerByStripeId(stripeCustomerId: string): Promise<CustomerRecord | null> {
    for (const customer of this.state.customers.values()) {
      if (customer.stripeCustomerId === stripeCustomerId) return customer
    }
    return null
  }

  async insertCustomer(customer: CustomerRecord): Promise<CustomerRecord> {
    if (!this.state.customers.has(customer.fusionAuthUserId)) {
      this.state.customers.set(customer.fusionAuthUserId, { ...customer })
    }
    return this.state.customers.get(customer.fusionAuthUserId) as CustomerRecord
  }

  async deleteCustomer(fusionAuthUserId: string): Promise<void> {
    this.state.customers.delete(fusionAuthUserId)
  }

  async upsertSubscription(subscription: SubscriptionRecord): Promise<void> {
    this.state.subscriptions.set(subscription.stripeSubscriptionId, {
      ...subscription,
      updatedAt: this.nextDate(),
    })
  }

  async findSubscriptionsByUserId(fusionAuthUserId: string): Promise<SubscriptionRecord[]> {
    return [...this.state.subscriptions.values()]
      .filter((subscription) => subscription.fusionAuthUserId === fusionAuthUserId)
      .sort((left, right) => (right.updatedAt?.getTime() ?? 0) - (left.updatedAt?.getTime() ?? 0))
  }

  async insertPurchase(purchase: PurchaseRecord): Promise<void> {
    if (this.state.purchases.has(purchase.checkoutSessionId)) return
    this.state.purchases.set(purchase.checkoutSessionId, {
      ...purchase,
      createdAt: this.nextDate(),
    })
  }

  async findPurchaseBySessionId(checkoutSessionId: string): Promise<PurchaseRecord | null> {
    return this.state.purchases.get(checkoutSessionId) ?? null
  }

  async updatePurchase(checkoutSessionId: string, update: PurchaseUpdate): Promise<void> {
    const purchase = this.state.purchases.get(checkoutSessionId)
    if (purchase) this.state.purchases.set(checkoutSessionId, { ...purchase, ...update })
  }

  async updatePurchaseByPaymentIntentId(
    paymentIntentId: string,
    update: PurchaseUpdate,
  ): Promise<number> {
    let updated = 0
    for (const [sessionId, purchase] of this.state.purchases) {
      if (purchase.stripePaymentIntentId === paymentIntentId) {
        this.state.purchases.set(sessionId, { ...purchase, ...update })
        updated += 1
      }
    }
    return updated
  }

  async findPurchasesByUserId(fusionAuthUserId: string): Promise<PurchaseRecord[]> {
    return [...this.state.purchases.values()]
      .filter((purchase) => purchase.fusionAuthUserId === fusionAuthUserId)
      .sort((left, right) => (right.createdAt?.getTime() ?? 0) - (left.createdAt?.getTime() ?? 0))
  }

  async processWebhookEventOnce(
    eventId: string,
    eventType: string,
    handler: (transactionStore: BillingStore) => Promise<void>,
  ): Promise<WebhookProcessingResult> {
    if (this.state.processedEventIds.has(eventId)) return 'duplicate'
    const snapshot = copyState(this.state)
    this.state.processedEventIds.set(eventId, eventType)
    try {
      await handler(this)
      return 'processed'
    } catch (error) {
      // Same as a rolled back transaction: forget the event and its writes.
      this.state = snapshot
      throw error
    }
  }
}
