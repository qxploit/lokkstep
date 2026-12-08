// BillingStore backed by Postgres through Drizzle ORM (postgres.js driver).
//
// One class serves both the normal connection and a transaction: Drizzle's
// transaction object has the same query API as the database object, so the
// store is simply constructed around whichever one should run the queries.
import { desc, eq } from 'drizzle-orm'
import type { PgDatabase } from 'drizzle-orm/pg-core'
import type { PostgresJsQueryResultHKT } from 'drizzle-orm/postgres-js'
import {
  type billingTables,
  customers,
  processedWebhookEvents,
  purchases,
  subscriptions,
} from './billing.schema.js'
import type {
  BillingStore,
  CustomerRecord,
  PurchaseRecord,
  PurchaseStatus,
  PurchaseUpdate,
  SubscriptionRecord,
  WebhookProcessingResult,
} from './billing-store.js'

/** A Drizzle database or transaction over the billing tables. */
export type BillingQueryExecutor = PgDatabase<PostgresJsQueryResultHKT, typeof billingTables>

/** Maps a stored purchase row to the record type (status is a plain text column). */
function toPurchaseRecord(row: typeof purchases.$inferSelect): PurchaseRecord {
  return {
    checkoutSessionId: row.checkoutSessionId,
    fusionAuthUserId: row.fusionAuthUserId,
    stripeCustomerId: row.stripeCustomerId,
    productLookupKey: row.productLookupKey,
    stripePriceId: row.stripePriceId,
    stripePaymentIntentId: row.stripePaymentIntentId,
    status: row.status as PurchaseStatus,
    amountTotal: row.amountTotal,
    currency: row.currency,
    createdAt: row.createdAt,
  }
}

export class DrizzleBillingStore implements BillingStore {
  constructor(private readonly executor: BillingQueryExecutor) {}

  async findCustomerByUserId(fusionAuthUserId: string): Promise<CustomerRecord | null> {
    const rows = await this.executor
      .select()
      .from(customers)
      .where(eq(customers.fusionAuthUserId, fusionAuthUserId))
      .limit(1)
    return rows[0] ?? null
  }

  async findCustomerByStripeId(stripeCustomerId: string): Promise<CustomerRecord | null> {
    const rows = await this.executor
      .select()
      .from(customers)
      .where(eq(customers.stripeCustomerId, stripeCustomerId))
      .limit(1)
    return rows[0] ?? null
  }

  async insertCustomer(customer: CustomerRecord): Promise<CustomerRecord> {
    // Two simultaneous first checkouts may both try to insert: the primary
    // key keeps one row and the loser reads the winner's link back.
    await this.executor.insert(customers).values(customer).onConflictDoNothing()
    const stored = await this.findCustomerByUserId(customer.fusionAuthUserId)
    if (!stored) throw new Error('Billing customer row missing right after insert')
    return stored
  }

  async deleteCustomer(fusionAuthUserId: string): Promise<void> {
    await this.executor.delete(customers).where(eq(customers.fusionAuthUserId, fusionAuthUserId))
  }

  async upsertSubscription(subscription: SubscriptionRecord): Promise<void> {
    const values = {
      stripeSubscriptionId: subscription.stripeSubscriptionId,
      fusionAuthUserId: subscription.fusionAuthUserId,
      stripeCustomerId: subscription.stripeCustomerId,
      status: subscription.status,
      priceLookupKey: subscription.priceLookupKey,
      stripePriceId: subscription.stripePriceId,
      seats: subscription.seats,
      currentPeriodEnd: subscription.currentPeriodEnd,
      cancelAtPeriodEnd: subscription.cancelAtPeriodEnd,
      updatedAt: new Date(),
    }
    await this.executor
      .insert(subscriptions)
      .values(values)
      .onConflictDoUpdate({ target: subscriptions.stripeSubscriptionId, set: values })
  }

  async findSubscriptionsByUserId(fusionAuthUserId: string): Promise<SubscriptionRecord[]> {
    return this.executor
      .select()
      .from(subscriptions)
      .where(eq(subscriptions.fusionAuthUserId, fusionAuthUserId))
      .orderBy(desc(subscriptions.updatedAt))
  }

  async insertPurchase(purchase: PurchaseRecord): Promise<void> {
    await this.executor
      .insert(purchases)
      .values({
        checkoutSessionId: purchase.checkoutSessionId,
        fusionAuthUserId: purchase.fusionAuthUserId,
        stripeCustomerId: purchase.stripeCustomerId,
        productLookupKey: purchase.productLookupKey,
        stripePriceId: purchase.stripePriceId,
        stripePaymentIntentId: purchase.stripePaymentIntentId,
        status: purchase.status,
        amountTotal: purchase.amountTotal,
        currency: purchase.currency,
      })
      .onConflictDoNothing()
  }

  async findPurchaseBySessionId(checkoutSessionId: string): Promise<PurchaseRecord | null> {
    const rows = await this.executor
      .select()
      .from(purchases)
      .where(eq(purchases.checkoutSessionId, checkoutSessionId))
      .limit(1)
    return rows[0] ? toPurchaseRecord(rows[0]) : null
  }

  async updatePurchase(checkoutSessionId: string, update: PurchaseUpdate): Promise<void> {
    await this.executor
      .update(purchases)
      .set({ ...update, updatedAt: new Date() })
      .where(eq(purchases.checkoutSessionId, checkoutSessionId))
  }

  async updatePurchaseByPaymentIntentId(
    paymentIntentId: string,
    update: PurchaseUpdate,
  ): Promise<number> {
    const updated = await this.executor
      .update(purchases)
      .set({ ...update, updatedAt: new Date() })
      .where(eq(purchases.stripePaymentIntentId, paymentIntentId))
      .returning({ checkoutSessionId: purchases.checkoutSessionId })
    return updated.length
  }

  async findPurchasesByUserId(fusionAuthUserId: string): Promise<PurchaseRecord[]> {
    const rows = await this.executor
      .select()
      .from(purchases)
      .where(eq(purchases.fusionAuthUserId, fusionAuthUserId))
      .orderBy(desc(purchases.createdAt))
    return rows.map(toPurchaseRecord)
  }

  async processWebhookEventOnce(
    eventId: string,
    eventType: string,
    handler: (transactionStore: BillingStore) => Promise<void>,
  ): Promise<WebhookProcessingResult> {
    return this.executor.transaction(async (transaction) => {
      // Claim the event Id first. If another delivery of the same event is
      // being processed right now, this insert waits for it to commit and
      // then conflicts, so the event is never handled twice in parallel.
      const claimed = await transaction
        .insert(processedWebhookEvents)
        .values({ eventId, type: eventType })
        .onConflictDoNothing()
        .returning({ eventId: processedWebhookEvents.eventId })
      if (claimed.length === 0) return 'duplicate'

      // Any error thrown here rolls back the claim as well as the writes.
      await handler(new DrizzleBillingStore(transaction))
      return 'processed'
    })
  }
}
