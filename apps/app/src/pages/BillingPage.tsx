// Billing page (/settings/billing): current plan, plans to subscribe to
// (per seat, monthly or yearly), the one-time products, and a "Manage
// billing" button that opens the Stripe Customer Portal.
//
// Subscribing sends the browser to Stripe Checkout. Coming back with
// ?checkout=success does NOT mean the subscription is recorded yet: the
// gateway records it when Stripe's webhook confirms the payment, usually
// within seconds, so the page re-checks for a short while and says so.
import { Badge, Button, Card, Input, SegmentedControl, Spinner } from '@lokkstep/ui'
import { useSearchParams } from '@solidjs/router'
import { useMutation, useQuery, useQueryClient } from '@tanstack/solid-query'
import { createMemo, createSignal, For, Match, onCleanup, Show, Switch } from 'solid-js'
import {
  BillingNotConfiguredError,
  type BillingPlanPrice,
  createCheckoutUrl,
  createPortalUrl,
  fetchBillingOverview,
  fetchBillingPlans,
  formatDate,
  formatMoney,
  groupSubscriptionPlans,
  MAX_SEATS,
  type SubscriptionPlan,
  yearlySavingsPercent,
} from '../lib/billing'

const PLANS_QUERY_KEY = ['billing', 'plans'] as const
const OVERVIEW_QUERY_KEY = ['billing', 'me'] as const

/** After a successful Checkout, poll GET /billing/me this often, for this long. */
const WEBHOOK_POLL_INTERVAL_MS = 3_000
const WEBHOOK_POLL_DURATION_MS = 60_000

/** Short, generic plan blurbs until real feature lists exist. */
const PLAN_TAGLINES: Record<string, string> = {
  free: 'Get started with Lokkstep.',
  lokkstep_pro: 'For individuals and small teams.',
  lokkstep_business: 'For growing teams.',
  lokkstep_max: 'For teams that need the most.',
}

/** Human labels for Stripe subscription statuses. */
const SUBSCRIPTION_STATUS_LABELS: Record<string, string> = {
  active: 'Active',
  trialing: 'Free trial',
  past_due: 'Payment failed, retrying',
  unpaid: 'Unpaid',
  paused: 'Paused',
  incomplete: 'Waiting for payment',
}

type BillingInterval = 'month' | 'year'

/** Banner shown after coming back from Stripe Checkout. */
function CheckoutReturnBanner(props: { status: string; onDismiss: () => void }) {
  return (
    <Card class={props.status === 'success' ? 'border-success/40' : ''}>
      <div class="flex items-start justify-between gap-4 text-body" role="status">
        <Show
          when={props.status === 'success'}
          fallback={<p>Checkout was cancelled. Nothing was charged.</p>}
        >
          <p>
            Thank you! Your payment is being confirmed by Stripe. Your subscription or purchase
            appears here as soon as that confirmation reaches us, usually within a few seconds.
          </p>
        </Show>
        <Button variant="ghost" onClick={() => props.onDismiss()}>
          Dismiss
        </Button>
      </div>
    </Card>
  )
}

export default function BillingPage() {
  const queryClient = useQueryClient()
  const [searchParams, setSearchParams] = useSearchParams<{ checkout?: string }>()
  const checkoutStatus = () => searchParams.checkout

  // Keep polling only for a while after a successful Checkout.
  const [pollingForWebhook, setPollingForWebhook] = createSignal(checkoutStatus() === 'success')
  if (pollingForWebhook()) {
    const timer = setTimeout(() => setPollingForWebhook(false), WEBHOOK_POLL_DURATION_MS)
    onCleanup(() => clearTimeout(timer))
  }

  const plansQuery = useQuery(() => ({
    queryKey: PLANS_QUERY_KEY,
    queryFn: fetchBillingPlans,
    // "Not configured" will not fix itself by retrying.
    retry: (failureCount, error) =>
      !(error instanceof BillingNotConfiguredError) && failureCount < 1,
  }))
  const overviewQuery = useQuery(() => ({
    queryKey: OVERVIEW_QUERY_KEY,
    queryFn: fetchBillingOverview,
    retry: (failureCount, error) =>
      !(error instanceof BillingNotConfiguredError) && failureCount < 1,
    refetchInterval: pollingForWebhook() ? WEBHOOK_POLL_INTERVAL_MS : false,
  }))

  const [billingInterval, setBillingInterval] = createSignal<BillingInterval>('year')
  const [seats, setSeats] = createSignal(1)
  const [actionError, setActionError] = createSignal<string | null>(null)

  const prices = () => plansQuery.data ?? []
  const subscriptionPlans = createMemo(() => groupSubscriptionPlans(prices()))
  const oneTimePrices = createMemo(() => prices().filter((price) => price.type === 'one_time'))
  const bestSavings = createMemo(() =>
    Math.max(0, ...subscriptionPlans().map((plan) => yearlySavingsPercent(plan) ?? 0)),
  )
  const priceByLookupKey = (lookupKey: string | null) =>
    prices().find((price) => price.lookupKey === lookupKey)

  const notConfigured = () =>
    plansQuery.error instanceof BillingNotConfiguredError ||
    overviewQuery.error instanceof BillingNotConfiguredError

  const subscription = () => overviewQuery.data?.subscription ?? null

  /** Leaves the app for a Stripe page returned by the gateway. */
  const redirectMutation = useMutation(() => ({
    mutationFn: (request: () => Promise<string>) => request(),
    onMutate: () => setActionError(null),
    onSuccess: (url: string) => window.location.assign(url),
    onError: (error: Error) => setActionError(error.message),
  }))

  const subscribe = (price: BillingPlanPrice) =>
    redirectMutation.mutate(() => createCheckoutUrl(price.lookupKey, seats()))
  const buyOnce = (price: BillingPlanPrice) =>
    redirectMutation.mutate(() => createCheckoutUrl(price.lookupKey, 1))
  const manageBilling = () => redirectMutation.mutate(createPortalUrl)

  const dismissCheckoutBanner = () => {
    setSearchParams({ checkout: undefined, session_id: undefined })
    setPollingForWebhook(false)
    void queryClient.invalidateQueries({ queryKey: OVERVIEW_QUERY_KEY })
  }

  /** The price of a plan for the chosen interval; monthly-only plans fall back to monthly. */
  const priceForInterval = (plan: SubscriptionPlan) =>
    billingInterval() === 'year' ? (plan.yearly ?? plan.monthly) : (plan.monthly ?? plan.yearly)

  const updateSeats = (rawValue: string) => {
    const parsed = Math.floor(Number(rawValue))
    setSeats(Number.isFinite(parsed) ? Math.min(MAX_SEATS, Math.max(1, parsed)) : 1)
  }

  return (
    <section class="mx-auto max-w-7xl space-y-6 px-4 py-6 sm:px-8 sm:py-8">
      <header class="space-y-1">
        <h1 class="text-title font-semibold">Billing</h1>
        <p class="text-body text-muted">Your plan, seats and payments.</p>
      </header>

      <Show when={checkoutStatus() === 'success' || checkoutStatus() === 'cancel'}>
        <CheckoutReturnBanner status={checkoutStatus() ?? ''} onDismiss={dismissCheckoutBanner} />
      </Show>

      <Switch>
        <Match when={notConfigured()}>
          <Card>
            <p class="font-medium">Billing is not configured yet.</p>
            <p class="mt-1 text-body text-muted">
              Payments are not set up on this server. You are on the Free plan.
            </p>
          </Card>
        </Match>

        <Match when={plansQuery.isPending || overviewQuery.isPending}>
          <Card>
            <div class="flex items-center gap-2 text-body text-muted" role="status">
              <Spinner />
              <span>Loading billing...</span>
            </div>
          </Card>
        </Match>

        <Match when={plansQuery.error ?? overviewQuery.error}>
          {(error) => (
            <Card>
              <p class="text-body text-danger">Could not load billing: {error().message}</p>
              <Button
                class="mt-3"
                variant="secondary"
                onClick={() => {
                  void plansQuery.refetch()
                  void overviewQuery.refetch()
                }}
              >
                Try again
              </Button>
            </Card>
          )}
        </Match>

        <Match when={overviewQuery.data}>
          {(overview) => (
            <>
              {/* Current plan */}
              <Card>
                <div class="flex flex-wrap items-start justify-between gap-4">
                  <div class="space-y-1">
                    <p class="text-caption uppercase tracking-wide text-muted">Current plan</p>
                    <Show
                      when={subscription()}
                      fallback={
                        <>
                          <p class="text-heading font-semibold">Free</p>
                          <p class="text-body text-muted">
                            {PLAN_TAGLINES.free} Upgrade any time below.
                          </p>
                        </>
                      }
                    >
                      {(current) => (
                        <>
                          <p class="text-heading font-semibold">
                            {priceByLookupKey(current().priceLookupKey)?.productName ??
                              'Subscription'}
                            <span class="ml-2 text-body font-normal text-muted">
                              {current().seats} {current().seats === 1 ? 'seat' : 'seats'}
                              {priceByLookupKey(current().priceLookupKey)?.interval === 'year'
                                ? ', billed yearly'
                                : ', billed monthly'}
                            </span>
                          </p>
                          <p class="text-body text-muted">
                            {SUBSCRIPTION_STATUS_LABELS[current().status] ?? current().status}
                            <Show when={current().currentPeriodEnd}>
                              {(periodEnd) => (
                                <>
                                  {current().cancelAtPeriodEnd
                                    ? ` - ends on ${formatDate(periodEnd())}`
                                    : current().status === 'trialing'
                                      ? ` - trial ends on ${formatDate(periodEnd())}`
                                      : ` - renews on ${formatDate(periodEnd())}`}
                                </>
                              )}
                            </Show>
                          </p>
                        </>
                      )}
                    </Show>
                  </div>
                  <Show when={overview().hasBillingAccount}>
                    <Button
                      variant="secondary"
                      onClick={manageBilling}
                      disabled={redirectMutation.isPending}
                    >
                      Manage billing
                    </Button>
                  </Show>
                </div>
                <Show when={subscription()}>
                  <p class="mt-3 text-caption text-muted">
                    Change seats, switch plan or billing period, update your card or cancel in
                    "Manage billing".
                  </p>
                </Show>
              </Card>

              <Show when={actionError()}>
                {(message) => (
                  <p class="text-body text-danger" role="alert">
                    {message()}
                  </p>
                )}
              </Show>

              {/* Plans */}
              <div class="space-y-4">
                <div class="flex flex-wrap items-center justify-between gap-4">
                  <SegmentedControl
                    label="Billing period"
                    value={billingInterval()}
                    onChange={(value) => setBillingInterval(value === 'year' ? 'year' : 'month')}
                    options={[
                      { value: 'month', label: 'Monthly' },
                      {
                        value: 'year',
                        label:
                          bestSavings() > 0 ? `Yearly (save up to ${bestSavings()}%)` : 'Yearly',
                      },
                    ]}
                  />

                  <Show when={!subscription()}>
                    <label for="billing-seats" class="flex items-center gap-2 text-body text-muted">
                      Seats
                      <Input
                        id="billing-seats"
                        type="number"
                        min="1"
                        max={MAX_SEATS}
                        value={seats()}
                        onChange={(event) => updateSeats(event.currentTarget.value)}
                        class="w-20 font-mono"
                      />
                    </label>
                  </Show>
                </div>

                <div class="grid gap-4 md:grid-cols-2 xl:grid-cols-4">
                  {/* Free: no Stripe price; it is what users have without a subscription. */}
                  <Card class="flex flex-col gap-3">
                    <div>
                      <p class="font-semibold">Free</p>
                      <p class="text-body text-muted">{PLAN_TAGLINES.free}</p>
                    </div>
                    <p class="text-title font-semibold tabular-nums">$0</p>
                    <div class="mt-auto">
                      <Show
                        when={!subscription()}
                        fallback={<p class="text-caption text-muted">Cancel to return to Free.</p>}
                      >
                        <Badge tone="success">Current plan</Badge>
                      </Show>
                    </div>
                  </Card>

                  <For each={subscriptionPlans()}>
                    {(plan) => {
                      const price = () => priceForInterval(plan)
                      const isCurrent = () =>
                        subscription()?.priceLookupKey === plan.monthly?.lookupKey ||
                        subscription()?.priceLookupKey === plan.yearly?.lookupKey
                      return (
                        <Card class="flex flex-col gap-3">
                          <div>
                            <p class="font-semibold">{plan.name}</p>
                            <p class="text-body text-muted">
                              {PLAN_TAGLINES[plan.productId] ?? plan.description}
                            </p>
                          </div>
                          <Show when={price()}>
                            {(shown) => (
                              <div>
                                <p class="text-title font-semibold tabular-nums">
                                  {formatMoney(
                                    shown().interval === 'year'
                                      ? Math.round((shown().unitAmount ?? 0) / 12)
                                      : (shown().unitAmount ?? 0),
                                    shown().currency,
                                  )}
                                  <span class="text-body font-normal text-muted">
                                    {' '}
                                    / seat / month
                                  </span>
                                </p>
                                <p class="text-caption text-muted">
                                  <Switch>
                                    <Match when={shown().interval === 'year'}>
                                      {formatMoney(shown().unitAmount ?? 0, shown().currency)} per
                                      seat billed yearly
                                      <Show when={yearlySavingsPercent(plan)}>
                                        {(savings) => (
                                          <span class="text-success"> (save {savings()}%)</span>
                                        )}
                                      </Show>
                                    </Match>
                                    <Match when={billingInterval() === 'year' && !plan.yearly}>
                                      Monthly billing only
                                    </Match>
                                    <Match when={true}>Billed monthly</Match>
                                  </Switch>
                                </p>
                                <Show when={!subscription() && seats() > 1}>
                                  <p class="text-caption text-muted">
                                    {formatMoney(
                                      (shown().unitAmount ?? 0) * seats(),
                                      shown().currency,
                                    )}{' '}
                                    for {seats()} seats per {shown().interval}
                                  </p>
                                </Show>
                              </div>
                            )}
                          </Show>
                          <ul class="space-y-1 text-body text-muted">
                            <li>Billed per seat</li>
                            <li>Add or remove seats any time</li>
                            <Show when={(price()?.trialPeriodDays ?? 0) > 0}>
                              <li class="text-success">
                                {price()?.trialPeriodDays}-day free trial
                              </li>
                            </Show>
                          </ul>
                          <div class="mt-auto">
                            <Switch>
                              <Match when={isCurrent()}>
                                <Badge tone="success">Current plan</Badge>
                              </Match>
                              <Match when={subscription()}>
                                <Button
                                  variant="secondary"
                                  class="w-full"
                                  onClick={manageBilling}
                                  disabled={redirectMutation.isPending}
                                >
                                  Switch in Manage billing
                                </Button>
                              </Match>
                              <Match when={price()}>
                                {(shown) => (
                                  <Button
                                    class="w-full"
                                    variant="primary"
                                    onClick={() => subscribe(shown())}
                                    disabled={redirectMutation.isPending}
                                  >
                                    {shown().trialPeriodDays > 0
                                      ? `Start ${shown().trialPeriodDays}-day free trial`
                                      : 'Subscribe'}
                                  </Button>
                                )}
                              </Match>
                            </Switch>
                          </div>
                        </Card>
                      )
                    }}
                  </For>
                </div>
                <p class="text-caption text-muted">
                  Prices are in US dollars and exclude tax. Any applicable tax is calculated at
                  checkout from your billing address.
                </p>
              </div>

              {/* One-time products */}
              <Show when={oneTimePrices().length > 0}>
                <div class="space-y-3">
                  <h2 class="text-heading font-semibold">One-time purchases</h2>
                  <For each={oneTimePrices()}>
                    {(price) => (
                      <Card class="flex flex-wrap items-center justify-between gap-4">
                        <div>
                          <p class="font-medium">{price.productName}</p>
                          <Show when={price.description}>
                            <p class="text-body text-muted">{price.description}</p>
                          </Show>
                        </div>
                        <div class="flex items-center gap-4">
                          <Show when={price.unitAmount !== null}>
                            <span class="font-semibold">
                              {formatMoney(price.unitAmount ?? 0, price.currency)}
                            </span>
                          </Show>
                          <Button
                            variant="secondary"
                            onClick={() => buyOnce(price)}
                            disabled={redirectMutation.isPending}
                          >
                            Buy
                          </Button>
                        </div>
                      </Card>
                    )}
                  </For>
                </div>
              </Show>

              {/* Purchase history */}
              <Show when={overview().purchases.length > 0}>
                <div class="space-y-3">
                  <h2 class="text-heading font-semibold">Your purchases</h2>
                  <Card>
                    <ul class="divide-y divide-border text-body">
                      <For each={overview().purchases}>
                        {(purchase) => (
                          <li class="flex flex-wrap justify-between gap-2 py-2">
                            <span>
                              {priceByLookupKey(purchase.productLookupKey)?.productName ??
                                purchase.productLookupKey}
                            </span>
                            <span class="text-muted">
                              {purchase.amountTotal !== null && purchase.currency
                                ? `${formatMoney(purchase.amountTotal, purchase.currency)} - `
                                : ''}
                              {purchase.status}
                              {purchase.createdAt ? ` - ${formatDate(purchase.createdAt)}` : ''}
                            </span>
                          </li>
                        )}
                      </For>
                    </ul>
                  </Card>
                </div>
              </Show>
            </>
          )}
        </Match>
      </Switch>
    </section>
  )
}
