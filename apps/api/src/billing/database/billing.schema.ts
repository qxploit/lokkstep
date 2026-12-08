// Tables of the `billing` Postgres schema, declared with Drizzle ORM.
//
// The gateway shares the Lokkstep database with the Rust core, which owns
// its own tables through sqlx migrations. Everything billing-related lives
// in a separate `billing` schema so neither side can touch the other's
// tables, and the migrations in apps/api/drizzle only ever create or alter
// objects inside that schema.
//
// Stripe stays the source of truth: these tables are a local copy kept in
// sync by webhooks, so the app can answer "what does this user have" without
// calling Stripe on every page load.
//
// After changing this file, run `bun run db:generate` in apps/api to write a
// new SQL migration, then `bun run db:migrate` to apply it.
import { bigint, boolean, index, integer, pgSchema, text, timestamp } from 'drizzle-orm/pg-core'

/** The dedicated Postgres schema for billing data. */
export const billingSchema = pgSchema('billing')

/**
 * One Stripe customer per Lokkstep user. The link is created by the gateway
 * before the first Checkout Session, so later webhooks can map a Stripe
 * customer Id back to the FusionAuth user without trusting metadata.
 */
export const customers = billingSchema.table('customers', {
  /** FusionAuth user Id (the access token's `sub`). */
  fusionAuthUserId: text('fusionauth_user_id').primaryKey(),
  /** Stripe customer Id (cus_...). */
  stripeCustomerId: text('stripe_customer_id').notNull().unique(),
  /** E-mail sent to Stripe when the customer was created, for support lookups. */
  email: text('email'),
  createdAt: timestamp('created_at', { withTimezone: true }).notNull().defaultNow(),
})

/**
 * Subscriptions as last seen in Stripe. Rows are written only by the webhook
 * handler (after re-reading the subscription from Stripe), never by the
 * success page, because renewals, failed payments and cancellations happen
 * long after checkout.
 */
export const subscriptions = billingSchema.table(
  'subscriptions',
  {
    /** Stripe subscription Id (sub_...). */
    stripeSubscriptionId: text('stripe_subscription_id').primaryKey(),
    fusionAuthUserId: text('fusionauth_user_id').notNull(),
    stripeCustomerId: text('stripe_customer_id').notNull(),
    /** Stripe status: active, trialing, past_due, canceled, unpaid, incomplete... */
    status: text('status').notNull(),
    /** lookup_key of the subscribed price (e.g. lokkstep_business_yearly), null if it has none. */
    priceLookupKey: text('price_lookup_key'),
    /** Stripe price Id (price_...), kept for when the lookup key moves to another price. */
    stripePriceId: text('stripe_price_id'),
    /** Number of seats paid for (the subscription item's quantity). */
    seats: integer('seats').notNull().default(1),
    /** End of the period already paid for. */
    currentPeriodEnd: timestamp('current_period_end', { withTimezone: true }),
    /** True when the customer asked to stop at the end of the current period. */
    cancelAtPeriodEnd: boolean('cancel_at_period_end').notNull().default(false),
    createdAt: timestamp('created_at', { withTimezone: true }).notNull().defaultNow(),
    updatedAt: timestamp('updated_at', { withTimezone: true }).notNull().defaultNow(),
  },
  (table) => [index('subscriptions_fusionauth_user_id_idx').on(table.fusionAuthUserId)],
)

/**
 * One-time purchases made through Checkout in `payment` mode. A row is
 * created as `pending` when the Checkout Session is created, then moved by
 * webhooks to paid / processing / failed / expired / refunded / disputed.
 */
export const purchases = billingSchema.table(
  'purchases',
  {
    /** Stripe Checkout Session Id (cs_...). */
    checkoutSessionId: text('checkout_session_id').primaryKey(),
    fusionAuthUserId: text('fusionauth_user_id').notNull(),
    stripeCustomerId: text('stripe_customer_id').notNull(),
    /** lookup_key of the purchased price (e.g. lokkstep_setup_once). */
    productLookupKey: text('product_lookup_key').notNull(),
    stripePriceId: text('stripe_price_id'),
    /** PaymentIntent Id (pi_...), known once paid; used to match refunds and disputes. */
    stripePaymentIntentId: text('stripe_payment_intent_id'),
    /** pending | processing | paid | failed | expired | refunded | disputed */
    status: text('status').notNull(),
    /** Total charged, tax included, in the currency's smallest unit (cents). */
    amountTotal: bigint('amount_total', { mode: 'number' }),
    /** ISO currency code in lower case (e.g. usd). */
    currency: text('currency'),
    createdAt: timestamp('created_at', { withTimezone: true }).notNull().defaultNow(),
    updatedAt: timestamp('updated_at', { withTimezone: true }).notNull().defaultNow(),
  },
  (table) => [
    index('purchases_fusionauth_user_id_idx').on(table.fusionAuthUserId),
    index('purchases_stripe_payment_intent_id_idx').on(table.stripePaymentIntentId),
  ],
)

/**
 * Stripe event Ids already handled. Stripe delivers webhooks at least once
 * (and retries on any non-2xx answer), so the same event can arrive several
 * times; inserting its Id first, in the same transaction as the changes it
 * causes, makes each event take effect exactly once.
 */
export const processedWebhookEvents = billingSchema.table('processed_webhook_events', {
  /** Stripe event Id (evt_...). */
  eventId: text('event_id').primaryKey(),
  /** Event type, e.g. checkout.session.completed (for debugging). */
  type: text('type').notNull(),
  processedAt: timestamp('processed_at', { withTimezone: true }).notNull().defaultNow(),
})

/** Every billing table, passed to Drizzle so queries are typed. */
export const billingTables = { customers, subscriptions, purchases, processedWebhookEvents }
