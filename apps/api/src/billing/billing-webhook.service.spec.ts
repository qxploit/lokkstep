// Unit tests for BillingWebhookService. Payloads are signed with Stripe's
// own test helper (webhooks.generateTestHeaderString) and verified by the
// real SDK code; only the Stripe API calls (subscriptions.retrieve) are
// mocked, and storage is the in-memory store.
import { BadRequestException, ServiceUnavailableException } from '@nestjs/common'
import Stripe from 'stripe'
import type { BillingConfig } from '../config/billing.config.js'
import { BillingWebhookService } from './billing-webhook.service.js'
import type { BillingDatabase } from './database/billing-database.js'
import { InMemoryBillingStore } from './testing/in-memory-billing-store.js'

const WEBHOOK_SECRET = 'whsec_unit_tests_only'
const CONFIG: BillingConfig = {
  stripeApiKey: 'rk_test_unit_tests_only',
  stripeWebhookSecret: WEBHOOK_SECRET,
  appUrl: 'http://app.test',
  databaseUrl: 'postgres://unit-tests',
}
const USER_ID = '00000000-0000-0000-0000-0000000000aa'
const CUSTOMER_ID = 'cus_test_1'

/** A delivery as Stripe would send it: JSON body plus its signature header. */
async function signedDelivery(event: { id: string; type: string; data: { object: unknown } }) {
  const payload = JSON.stringify({ object: 'event', api_version: '2026-11-18.endive', ...event })
  const signature = await Stripe.webhooks.generateTestHeaderStringAsync({
    payload,
    secret: WEBHOOK_SECRET,
  })
  return { body: Buffer.from(payload), signature }
}

/** A Stripe subscription as subscriptions.retrieve returns it. */
function fakeSubscription(overrides: Record<string, unknown> = {}) {
  return {
    id: 'sub_1',
    object: 'subscription',
    customer: CUSTOMER_ID,
    status: 'active',
    cancel_at_period_end: false,
    cancel_at: null,
    metadata: {},
    items: {
      data: [
        {
          quantity: 4,
          current_period_end: 1_798_761_600, // 2027-01-01T00:00:00Z
          price: { id: 'price_business_yearly', lookup_key: 'lokkstep_business_yearly' },
        },
      ],
    },
    ...overrides,
  }
}

describe('BillingWebhookService', () => {
  let store: InMemoryBillingStore
  let retrieveSubscription: ReturnType<typeof vi.fn>
  let service: BillingWebhookService

  beforeEach(async () => {
    store = new InMemoryBillingStore()
    await store.insertCustomer({
      fusionAuthUserId: USER_ID,
      stripeCustomerId: CUSTOMER_ID,
      email: 'ada@lokkstep.test',
    })
    retrieveSubscription = vi.fn().mockResolvedValue(fakeSubscription())
    // Real signature checking (Stripe.webhooks) with a mocked API surface.
    const stripe = {
      webhooks: Stripe.webhooks,
      subscriptions: { retrieve: retrieveSubscription },
    } as unknown as Stripe
    service = new BillingWebhookService(stripe, CONFIG, { store } as unknown as BillingDatabase)
  })

  it('refuses a payload whose signature does not match (400)', async () => {
    const { body } = await signedDelivery({
      id: 'evt_forged',
      type: 'customer.subscription.updated',
      data: { object: { id: 'sub_1' } },
    })
    const forgedSignature = await Stripe.webhooks.generateTestHeaderStringAsync({
      payload: body.toString(),
      secret: 'whsec_someone_else',
    })

    await expect(service.handleDelivery(body, forgedSignature)).rejects.toBeInstanceOf(
      BadRequestException,
    )
    await expect(service.handleDelivery(body, undefined)).rejects.toBeInstanceOf(
      BadRequestException,
    )
    expect(retrieveSubscription).not.toHaveBeenCalled()
    expect(store.state.processedEventIds.size).toBe(0)
  })

  it('refuses a body changed after signing (400)', async () => {
    const { body, signature } = await signedDelivery({
      id: 'evt_tampered',
      type: 'customer.subscription.updated',
      data: { object: { id: 'sub_1' } },
    })
    const tampered = Buffer.from(body.toString().replace('sub_1', 'sub_2'))
    await expect(service.handleDelivery(tampered, signature)).rejects.toBeInstanceOf(
      BadRequestException,
    )
  })

  it('answers 503 when the webhook secret is not configured', async () => {
    const unconfigured = new BillingWebhookService(
      { webhooks: Stripe.webhooks } as unknown as Stripe,
      { ...CONFIG, stripeWebhookSecret: null },
      { store } as unknown as BillingDatabase,
    )
    const { body, signature } = await signedDelivery({
      id: 'evt_1',
      type: 'invoice.paid',
      data: { object: {} },
    })
    await expect(unconfigured.handleDelivery(body, signature)).rejects.toBeInstanceOf(
      ServiceUnavailableException,
    )
  })

  it('syncs a subscription (status, seats, lookup key, period end) from Stripe', async () => {
    retrieveSubscription.mockResolvedValue(fakeSubscription({ cancel_at_period_end: true }))
    const { body, signature } = await signedDelivery({
      id: 'evt_sub_updated',
      type: 'customer.subscription.updated',
      // Deliberately stale payload: the handler must use the retrieved state.
      data: { object: { id: 'sub_1', status: 'incomplete' } },
    })

    await expect(service.handleDelivery(body, signature)).resolves.toBe('processed')

    expect(retrieveSubscription).toHaveBeenCalledWith('sub_1')
    expect(store.state.subscriptions.get('sub_1')).toMatchObject({
      fusionAuthUserId: USER_ID,
      stripeCustomerId: CUSTOMER_ID,
      status: 'active',
      priceLookupKey: 'lokkstep_business_yearly',
      stripePriceId: 'price_business_yearly',
      seats: 4,
      currentPeriodEnd: new Date('2027-01-01T00:00:00Z'),
      cancelAtPeriodEnd: true,
    })
  })

  it('processes the same event only once when Stripe delivers it twice', async () => {
    const delivery = await signedDelivery({
      id: 'evt_twice',
      type: 'customer.subscription.created',
      data: { object: { id: 'sub_1' } },
    })

    await expect(service.handleDelivery(delivery.body, delivery.signature)).resolves.toBe(
      'processed',
    )
    await expect(service.handleDelivery(delivery.body, delivery.signature)).resolves.toBe(
      'duplicate',
    )
    expect(retrieveSubscription).toHaveBeenCalledTimes(1)
    expect(store.state.processedEventIds.get('evt_twice')).toBe('customer.subscription.created')
  })

  it('keeps no trace of a failed event, so the retry can process it', async () => {
    retrieveSubscription.mockRejectedValueOnce(new Error('Stripe temporarily unavailable'))
    const delivery = await signedDelivery({
      id: 'evt_retry',
      type: 'customer.subscription.updated',
      data: { object: { id: 'sub_1' } },
    })

    await expect(service.handleDelivery(delivery.body, delivery.signature)).rejects.toThrow()
    expect(store.state.processedEventIds.has('evt_retry')).toBe(false)

    await expect(service.handleDelivery(delivery.body, delivery.signature)).resolves.toBe(
      'processed',
    )
    expect(store.state.subscriptions.get('sub_1')?.status).toBe('active')
  })

  it('syncs the subscription of a paid or failed invoice', async () => {
    retrieveSubscription.mockResolvedValue(fakeSubscription({ status: 'past_due' }))
    const { body, signature } = await signedDelivery({
      id: 'evt_invoice_failed',
      type: 'invoice.payment_failed',
      data: {
        object: { id: 'in_1', parent: { subscription_details: { subscription: 'sub_1' } } },
      },
    })

    await service.handleDelivery(body, signature)

    expect(store.state.subscriptions.get('sub_1')?.status).toBe('past_due')
  })

  it('fulfils a one-time purchase only once the payment is confirmed', async () => {
    await store.insertPurchase({
      checkoutSessionId: 'cs_1',
      fusionAuthUserId: USER_ID,
      stripeCustomerId: CUSTOMER_ID,
      productLookupKey: 'lokkstep_setup_once',
      stripePriceId: 'price_setup',
      stripePaymentIntentId: null,
      status: 'pending',
      amountTotal: null,
      currency: null,
    })
    const session = {
      id: 'cs_1',
      object: 'checkout.session',
      mode: 'payment',
      customer: CUSTOMER_ID,
      payment_intent: 'pi_1',
      amount_total: 5363,
      currency: 'usd',
      metadata: {},
    }

    // Delayed payment method: completed, but the money has not arrived.
    const completed = await signedDelivery({
      id: 'evt_completed',
      type: 'checkout.session.completed',
      data: { object: { ...session, payment_status: 'unpaid' } },
    })
    await service.handleDelivery(completed.body, completed.signature)
    expect(store.state.purchases.get('cs_1')?.status).toBe('processing')

    const succeeded = await signedDelivery({
      id: 'evt_async_succeeded',
      type: 'checkout.session.async_payment_succeeded',
      data: { object: { ...session, payment_status: 'paid' } },
    })
    await service.handleDelivery(succeeded.body, succeeded.signature)
    expect(store.state.purchases.get('cs_1')).toMatchObject({
      status: 'paid',
      stripePaymentIntentId: 'pi_1',
      amountTotal: 5363,
      currency: 'usd',
    })

    // A full refund later ends the purchase.
    const refunded = await signedDelivery({
      id: 'evt_refunded',
      type: 'charge.refunded',
      data: { object: { id: 'ch_1', payment_intent: 'pi_1', refunded: true } },
    })
    await service.handleDelivery(refunded.body, refunded.signature)
    expect(store.state.purchases.get('cs_1')?.status).toBe('refunded')
  })

  it('acknowledges event types it does not act on without recording them', async () => {
    const { body, signature } = await signedDelivery({
      id: 'evt_other',
      type: 'product.updated',
      data: { object: { id: 'prod_1' } },
    })
    await expect(service.handleDelivery(body, signature)).resolves.toBe('ignored')
    expect(store.state.processedEventIds.size).toBe(0)
  })
})
