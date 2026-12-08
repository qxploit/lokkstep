// Unit tests for BillingService and BillingConfiguredGuard. Stripe is a
// mock object and storage is the in-memory store, so no network or database
// is used.
import {
  BadRequestException,
  ConflictException,
  NotFoundException,
  ServiceUnavailableException,
} from '@nestjs/common'
import type Stripe from 'stripe'
import type { AuthenticatedUser } from '../auth/authenticated-user.js'
import { SessionAuthGuard } from '../auth/session-auth.guard.js'
import type { BillingConfig } from '../config/billing.config.js'
import { BillingController } from './billing.controller.js'
import { BillingService } from './billing.service.js'
import { CHECKOUT_INTEGRATION_IDENTIFIER, MAX_SEATS } from './billing-catalog.js'
import { BillingConfiguredGuard } from './billing-configured.guard.js'
import type { BillingDatabase } from './database/billing-database.js'
import { InMemoryBillingStore } from './testing/in-memory-billing-store.js'

const CONFIG: BillingConfig = {
  stripeApiKey: 'rk_test_unit_tests_only',
  stripeWebhookSecret: 'whsec_unit_tests_only',
  appUrl: 'http://app.test',
  databaseUrl: 'postgres://unit-tests',
}

const USER: AuthenticatedUser = {
  id: '00000000-0000-0000-0000-0000000000aa',
  email: 'ada@lokkstep.test',
  roles: ['user'],
}

/** A Stripe Price as prices.list returns it (product expanded when asked). */
function fakePrice(
  lookupKey: string,
  type: 'recurring' | 'one_time',
  overrides: Partial<Stripe.Price> = {},
): Stripe.Price {
  return {
    id: `price_${lookupKey}`,
    object: 'price',
    lookup_key: lookupKey,
    type,
    currency: 'usd',
    unit_amount: 1000,
    tax_behavior: 'exclusive',
    recurring: type === 'recurring' ? { interval: 'month', interval_count: 1 } : null,
    product: {
      id: 'prod_test',
      object: 'product',
      active: true,
      name: 'Lokkstep Pro',
      description: 'Lokkstep Pro, billed per seat.',
    },
    ...overrides,
  } as unknown as Stripe.Price
}

/** The Stripe methods BillingService uses, as Vitest mocks. */
function createStripeMock() {
  const mock = {
    prices: { list: vi.fn() },
    customers: { create: vi.fn(), retrieve: vi.fn() },
    checkout: { sessions: { create: vi.fn() } },
    billingPortal: { sessions: { create: vi.fn() } },
  }
  mock.customers.create.mockResolvedValue({ id: 'cus_test_1' })
  mock.customers.retrieve.mockImplementation(async (id: string) => ({ id, deleted: undefined }))
  mock.checkout.sessions.create.mockImplementation(async () => ({
    id: `cs_test_${mock.checkout.sessions.create.mock.calls.length}`,
    url: 'https://checkout.stripe.test/session',
    amount_total: 1000,
    currency: 'usd',
  }))
  mock.billingPortal.sessions.create.mockResolvedValue({ url: 'https://portal.stripe.test' })
  return mock
}

describe('BillingService', () => {
  let stripe: ReturnType<typeof createStripeMock>
  let store: InMemoryBillingStore
  let service: BillingService

  beforeEach(() => {
    stripe = createStripeMock()
    store = new InMemoryBillingStore()
    service = new BillingService(stripe as unknown as Stripe, CONFIG, {
      store,
    } as unknown as BillingDatabase)
  })

  describe('checkout', () => {
    it('opens a per-seat subscription Checkout for a recurring price, with Stripe Tax on', async () => {
      stripe.prices.list.mockResolvedValue({
        data: [fakePrice('lokkstep_pro_monthly', 'recurring')],
      })

      const result = await service.createCheckout(USER, 'lokkstep_pro_monthly', 3)

      expect(result).toEqual({ url: 'https://checkout.stripe.test/session' })
      const params = stripe.checkout.sessions.create.mock.calls[0]?.[0]
      expect(params).toMatchObject({
        mode: 'subscription',
        customer: 'cus_test_1',
        client_reference_id: USER.id,
        // Seats = quantity, still adjustable by the customer in Checkout.
        line_items: [
          {
            price: 'price_lokkstep_pro_monthly',
            quantity: 3,
            adjustable_quantity: { enabled: true, minimum: 1, maximum: MAX_SEATS },
          },
        ],
        automatic_tax: { enabled: true },
        billing_address_collection: 'required',
        customer_update: { address: 'auto', name: 'auto' },
        integration_identifier: CHECKOUT_INTEGRATION_IDENTIFIER,
        success_url:
          'http://app.test/settings/billing?checkout=success&session_id={CHECKOUT_SESSION_ID}',
        cancel_url: 'http://app.test/settings/billing?checkout=cancel',
        // Pro comes with a 30-day free trial on a first subscription.
        subscription_data: {
          metadata: { fusionauth_user_id: USER.id },
          trial_period_days: 30,
        },
      })
      // Dynamic payment methods: the parameter must never be sent.
      expect(params).not.toHaveProperty('payment_method_types')
      // Subscriptions are recorded by webhooks only, never at checkout time.
      expect(store.state.subscriptions.size).toBe(0)
      expect(store.state.purchases.size).toBe(0)
    })

    it('opens a payment Checkout for a one-time price and lists it as pending', async () => {
      stripe.prices.list.mockResolvedValue({
        data: [fakePrice('lokkstep_setup_once', 'one_time')],
      })

      await service.createCheckout(USER, 'lokkstep_setup_once')

      const params = stripe.checkout.sessions.create.mock.calls[0]?.[0]
      expect(params).toMatchObject({
        mode: 'payment',
        automatic_tax: { enabled: true },
        line_items: [{ price: 'price_lokkstep_setup_once', quantity: 1 }],
      })
      expect(params).not.toHaveProperty('payment_method_types')
      expect(params).not.toHaveProperty('subscription_data')
      const purchase = store.state.purchases.get('cs_test_1')
      expect(purchase).toMatchObject({
        status: 'pending',
        fusionAuthUserId: USER.id,
        productLookupKey: 'lokkstep_setup_once',
      })
    })

    it('creates the Stripe customer once, then reuses it', async () => {
      stripe.prices.list.mockResolvedValue({
        data: [fakePrice('lokkstep_setup_once', 'one_time')],
      })

      await service.createCheckout(USER, 'lokkstep_setup_once')
      await service.createCheckout(USER, 'lokkstep_setup_once')

      expect(stripe.customers.create).toHaveBeenCalledTimes(1)
      expect(stripe.customers.create).toHaveBeenCalledWith(
        { email: USER.email, metadata: { fusionauth_user_id: USER.id } },
        { idempotencyKey: `lokkstep-customer-${USER.id}-first` },
      )
      for (const [params] of stripe.checkout.sessions.create.mock.calls) {
        expect(params.customer).toBe('cus_test_1')
      }
      expect(store.state.customers.get(USER.id)?.stripeCustomerId).toBe('cus_test_1')
    })

    it('defaults to one seat and gives no trial on plans without one', async () => {
      stripe.prices.list.mockResolvedValue({
        data: [fakePrice('lokkstep_business_yearly', 'recurring')],
      })

      await service.createCheckout(USER, 'lokkstep_business_yearly')

      const params = stripe.checkout.sessions.create.mock.calls[0]?.[0]
      expect(params.line_items[0].quantity).toBe(1)
      expect(params.subscription_data).not.toHaveProperty('trial_period_days')
    })

    it('gives no second Pro trial to a user who already had a subscription', async () => {
      await store.upsertSubscription({
        stripeSubscriptionId: 'sub_old',
        fusionAuthUserId: USER.id,
        stripeCustomerId: 'cus_test_1',
        status: 'canceled',
        priceLookupKey: 'lokkstep_pro_monthly',
        stripePriceId: 'price_1',
        seats: 1,
        currentPeriodEnd: null,
        cancelAtPeriodEnd: false,
      })
      stripe.prices.list.mockResolvedValue({
        data: [fakePrice('lokkstep_pro_monthly', 'recurring')],
      })

      await service.createCheckout(USER, 'lokkstep_pro_monthly')

      const params = stripe.checkout.sessions.create.mock.calls[0]?.[0]
      expect(params.subscription_data).not.toHaveProperty('trial_period_days')
    })

    it('replaces a customer that was deleted in Stripe', async () => {
      await store.insertCustomer({
        fusionAuthUserId: USER.id,
        stripeCustomerId: 'cus_gone',
        email: null,
      })
      stripe.customers.retrieve.mockResolvedValue({ id: 'cus_gone', deleted: true })
      stripe.customers.create.mockResolvedValue({ id: 'cus_new' })
      stripe.prices.list.mockResolvedValue({
        data: [fakePrice('lokkstep_setup_once', 'one_time')],
      })

      await service.createCheckout(USER, 'lokkstep_setup_once')

      expect(stripe.customers.create.mock.calls[0]?.[1]).toEqual({
        idempotencyKey: `lokkstep-customer-${USER.id}-cus_gone`,
      })
      expect(stripe.checkout.sessions.create.mock.calls[0]?.[0].customer).toBe('cus_new')
      expect(store.state.customers.get(USER.id)?.stripeCustomerId).toBe('cus_new')
    })

    it('refuses a second subscription while one is live (409)', async () => {
      await store.insertCustomer({
        fusionAuthUserId: USER.id,
        stripeCustomerId: 'cus_test_1',
        email: USER.email,
      })
      await store.upsertSubscription({
        stripeSubscriptionId: 'sub_1',
        fusionAuthUserId: USER.id,
        stripeCustomerId: 'cus_test_1',
        status: 'active',
        priceLookupKey: 'lokkstep_pro_monthly',
        stripePriceId: 'price_1',
        seats: 1,
        currentPeriodEnd: null,
        cancelAtPeriodEnd: false,
      })
      stripe.prices.list.mockResolvedValue({
        data: [fakePrice('lokkstep_business_monthly', 'recurring')],
      })

      await expect(
        service.createCheckout(USER, 'lokkstep_business_monthly'),
      ).rejects.toBeInstanceOf(ConflictException)
      expect(stripe.checkout.sessions.create).not.toHaveBeenCalled()
    })

    it('refuses lookup keys outside the catalog (400) and missing prices (404)', async () => {
      await expect(service.createCheckout(USER, 'someone_elses_price')).rejects.toBeInstanceOf(
        BadRequestException,
      )
      stripe.prices.list.mockResolvedValue({ data: [] })
      await expect(service.createCheckout(USER, 'lokkstep_max_yearly')).rejects.toBeInstanceOf(
        NotFoundException,
      )
    })
  })

  it('lists active catalog plans in catalog order and caches them', async () => {
    stripe.prices.list.mockResolvedValue({
      data: [
        fakePrice('lokkstep_setup_once', 'one_time'),
        fakePrice('lokkstep_pro_monthly', 'recurring'),
        // An archived product is not offered.
        fakePrice('lokkstep_business_monthly', 'recurring', {
          product: { id: 'prod_old', active: false, name: 'Old' } as Stripe.Product,
        }),
      ],
    })

    const plans = await service.listPlans()
    await service.listPlans()

    expect(plans.map((plan) => plan.lookupKey)).toEqual([
      'lokkstep_pro_monthly',
      'lokkstep_setup_once',
    ])
    expect(plans[0]).toMatchObject({
      type: 'recurring',
      interval: 'month',
      unitAmount: 1000,
      productId: 'prod_test',
      trialPeriodDays: 30,
    })
    expect(plans[1]?.trialPeriodDays).toBe(0)
    expect(stripe.prices.list).toHaveBeenCalledTimes(1)
    expect(stripe.prices.list.mock.calls[0]?.[0]).toMatchObject({
      active: true,
      expand: ['data.product'],
    })
  })

  it('opens the Customer Portal only for users with a billing account', async () => {
    await expect(service.createPortalSession(USER)).rejects.toBeInstanceOf(NotFoundException)

    await store.insertCustomer({
      fusionAuthUserId: USER.id,
      stripeCustomerId: 'cus_9',
      email: null,
    })
    await expect(service.createPortalSession(USER)).resolves.toEqual({
      url: 'https://portal.stripe.test',
    })
    expect(stripe.billingPortal.sessions.create).toHaveBeenCalledWith({
      customer: 'cus_9',
      return_url: 'http://app.test/settings/billing',
    })
  })
})

describe('BillingConfiguredGuard', () => {
  it('answers 503 when no Stripe key is configured', () => {
    const guard = new BillingConfiguredGuard(null, {
      store: new InMemoryBillingStore(),
    } as unknown as BillingDatabase)
    expect(() => guard.canActivate()).toThrow(ServiceUnavailableException)
  })

  it('answers 503 when no database is configured', () => {
    const guard = new BillingConfiguredGuard({} as Stripe, { store: null } as BillingDatabase)
    expect(() => guard.canActivate()).toThrow(ServiceUnavailableException)
  })

  it('lets the request through when Stripe and the database are configured', () => {
    const guard = new BillingConfiguredGuard(
      {} as Stripe,
      {
        store: new InMemoryBillingStore(),
      } as unknown as BillingDatabase,
    )
    expect(guard.canActivate()).toBe(true)
  })

  it('runs before the session guard, so "not configured" wins over "sign in"', () => {
    const guards = Reflect.getMetadata('__guards__', BillingController) as unknown[]
    expect(guards).toEqual([BillingConfiguredGuard, SessionAuthGuard])
  })
})
