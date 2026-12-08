// Billing page (/settings/billing): current plan, plans to subscribe to
// (per seat, monthly or yearly), the one-time products, and a "Manage
// billing" button that opens the Stripe Customer Portal.
//
// Subscribing sends the browser to Stripe Checkout. Coming back with
// ?checkout=success does NOT mean the subscription is recorded yet: the
// gateway records it when Stripe's webhook confirms the payment, usually
// within seconds, so the page re-checks for a short while and says so.
import { useSearchParams } from '@solidjs/router'
import { useMutation, useQuery, useQueryClient } from '@tanstack/solid-query'
import {
  createMemo,
  createSignal,
  For,
  Match,
  onCleanup,
  type ParentProps,
  Show,
  Switch,
} from 'solid-js'
import { Button } from '../components/ui/Button'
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

/** Bordered panel used for every block of the page. */
function Panel(props: ParentProps<{ class?: string }>) {
  return (
    <div class={`rounded-lg border border-neutral-800 bg-neutral-900 p-5 ${props.class ?? ''}`}>
      {props.children}
    </div>
  )
}

/** Banner shown after coming back from Stripe Checkout. */
function CheckoutReturnBanner(props: { status: string; onDismiss: () => void }) {
  return (
    <Panel
      class={
        props.status === 'success'
          ? 'border-emerald-700/60 bg-emerald-950/40'
          : 'border-neutral-700'
      }
    >
      <div class="flex items-start justify-between gap-4 text-sm" role="status">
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
    </Panel>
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
    <section class="max-w-5xl space-y-6">
      <header class="space-y-1">
        <h1 class="text-2xl font-semibold tracking-tight">Billing</h1>
        <p class="text-sm text-neutral-400">Your plan, seats and payments.</p>
      </header>

      <Show when={checkoutStatus() === 'success' || checkoutStatus() === 'cancel'}>
        <CheckoutReturnBanner status={checkoutStatus() ?? ''} onDismiss={dismissCheckoutBanner} />
      </Show>

      <Switch>
        <Match when={notConfigured()}>
          <Panel>
            <p class="font-medium">Billing is not configured yet.</p>
            <p class="mt-1 text-sm text-neutral-400">
              Payments are not set up on this server. You are on the Free plan.
            </p>
          </Panel>
        </Match>

        <Match when={plansQuery.isPending || overviewQuery.isPending}>
          <Panel>
            <p class="text-sm text-neutral-400" role="status">
              Loading billing...
            </p>
          </Panel>
        </Match>

        <Match when={plansQuery.error ?? overviewQuery.error}>
          {(error) => (
            <Panel>
              <p class="text-sm text-red-400">Could not load billing: {error().message}</p>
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
            </Panel>
          )}
        </Match>

        <Match when={overviewQuery.data}>
          {(overview) => (
            <>
              {/* Current plan */}
              <Panel>
                <div class="flex flex-wrap items-start justify-between gap-4">
                  <div class="space-y-1">
                    <p class="text-xs uppercase tracking-wide text-neutral-500">Current plan</p>
                    <Show
                      when={subscription()}
                      fallback={
                        <>
                          <p class="text-lg font-semibold">Free</p>
                          <p class="text-sm text-neutral-400">
                            {PLAN_TAGLINES.free} Upgrade any time below.
                          </p>
                        </>
                      }
                    >
                      {(current) => (
                        <>
                          <p class="text-lg font-semibold">
                            {priceByLookupKey(current().priceLookupKey)?.productName ??
                              'Subscription'}
                            <span class="ml-2 text-sm font-normal text-neutral-400">
                              {current().seats} {current().seats === 1 ? 'seat' : 'seats'}
                              {priceByLookupKey(current().priceLookupKey)?.interval === 'year'
                                ? ', billed yearly'
                                : ', billed monthly'}
                            </span>
                          </p>
                          <p class="text-sm text-neutral-400">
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
                  <p class="mt-3 text-xs text-neutral-500">
                    Change seats, switch plan or billing period, update your card or cancel in
                    "Manage billing".
                  </p>
                </Show>
              </Panel>

              <Show when={actionError()}>
                {(message) => (
                  <p class="text-sm text-red-400" role="alert">
                    {message()}
                  </p>
                )}
              </Show>

              {/* Plans */}
              <div class="space-y-4">
                <div class="flex flex-wrap items-center justify-between gap-4">
                  <fieldset class="inline-flex rounded-md border border-neutral-800 bg-neutral-900 p-1">
                    <legend class="sr-only">Billing period</legend>
                    <For each={['month', 'year'] as BillingInterval[]}>
                      {(option) => (
                        <button
                          type="button"
                          aria-pressed={billingInterval() === option}
                          class={`rounded px-3 py-1 text-sm transition-colors ${
                            billingInterval() === option
                              ? 'bg-neutral-700 text-neutral-100'
                              : 'text-neutral-400 hover:text-neutral-100'
                          }`}
                          onClick={() => setBillingInterval(option)}
                        >
                          {option === 'month' ? 'Monthly' : 'Yearly'}
                          <Show when={option === 'year' && bestSavings() > 0}>
                            <span class="ml-1 text-emerald-400">save up to {bestSavings()}%</span>
                          </Show>
                        </button>
                      )}
                    </For>
                  </fieldset>

                  <Show when={!subscription()}>
                    <label class="flex items-center gap-2 text-sm text-neutral-400">
                      Seats
                      <input
                        type="number"
                        min="1"
                        max={MAX_SEATS}
                        value={seats()}
                        onChange={(event) => updateSeats(event.currentTarget.value)}
                        class="w-20 rounded-md border border-neutral-700 bg-neutral-950 px-2 py-1 text-neutral-100"
                      />
                    </label>
                  </Show>
                </div>

                <div class="grid gap-4 md:grid-cols-2 xl:grid-cols-4">
                  {/* Free: no Stripe price; it is what users have without a subscription. */}
                  <Panel class="flex flex-col gap-3">
                    <div>
                      <p class="font-semibold">Free</p>
                      <p class="text-sm text-neutral-400">{PLAN_TAGLINES.free}</p>
                    </div>
                    <p class="text-2xl font-semibold">$0</p>
                    <div class="mt-auto">
                      <Show
                        when={!subscription()}
                        fallback={<p class="text-xs text-neutral-500">Cancel to return to Free.</p>}
                      >
                        <p class="text-sm text-emerald-400">Current plan</p>
                      </Show>
                    </div>
                  </Panel>

                  <For each={subscriptionPlans()}>
                    {(plan) => {
                      const price = () => priceForInterval(plan)
                      const isCurrent = () =>
                        subscription()?.priceLookupKey === plan.monthly?.lookupKey ||
                        subscription()?.priceLookupKey === plan.yearly?.lookupKey
                      return (
                        <Panel class="flex flex-col gap-3">
                          <div>
                            <p class="font-semibold">{plan.name}</p>
                            <p class="text-sm text-neutral-400">
                              {PLAN_TAGLINES[plan.productId] ?? plan.description}
                            </p>
                          </div>
                          <Show when={price()}>
                            {(shown) => (
                              <div>
                                <p class="text-2xl font-semibold">
                                  {formatMoney(
                                    shown().interval === 'year'
                                      ? Math.round((shown().unitAmount ?? 0) / 12)
                                      : (shown().unitAmount ?? 0),
                                    shown().currency,
                                  )}
                                  <span class="text-sm font-normal text-neutral-400">
                                    {' '}
                                    / seat / month
                                  </span>
                                </p>
                                <p class="text-xs text-neutral-500">
                                  <Switch>
                                    <Match when={shown().interval === 'year'}>
                                      {formatMoney(shown().unitAmount ?? 0, shown().currency)} per
                                      seat billed yearly
                                      <Show when={yearlySavingsPercent(plan)}>
                                        {(savings) => (
                                          <span class="text-emerald-400"> (save {savings()}%)</span>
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
                                  <p class="text-xs text-neutral-500">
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
                          <ul class="space-y-1 text-sm text-neutral-400">
                            <li>Billed per seat</li>
                            <li>Add or remove seats any time</li>
                            <Show when={(price()?.trialPeriodDays ?? 0) > 0}>
                              <li class="text-emerald-400">
                                {price()?.trialPeriodDays}-day free trial
                              </li>
                            </Show>
                          </ul>
                          <div class="mt-auto">
                            <Switch>
                              <Match when={isCurrent()}>
                                <p class="text-sm text-emerald-400">Current plan</p>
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
                        </Panel>
                      )
                    }}
                  </For>
                </div>
                <p class="text-xs text-neutral-500">
                  Prices are in US dollars and exclude tax. Any applicable tax is calculated at
                  checkout from your billing address.
                </p>
              </div>

              {/* One-time products */}
              <Show when={oneTimePrices().length > 0}>
                <div class="space-y-3">
                  <h2 class="text-lg font-semibold">One-time purchases</h2>
                  <For each={oneTimePrices()}>
                    {(price) => (
                      <Panel class="flex flex-wrap items-center justify-between gap-4">
                        <div>
                          <p class="font-medium">{price.productName}</p>
                          <Show when={price.description}>
                            <p class="text-sm text-neutral-400">{price.description}</p>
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
                      </Panel>
                    )}
                  </For>
                </div>
              </Show>

              {/* Purchase history */}
              <Show when={overview().purchases.length > 0}>
                <div class="space-y-3">
                  <h2 class="text-lg font-semibold">Your purchases</h2>
                  <Panel>
                    <ul class="divide-y divide-neutral-800 text-sm">
                      <For each={overview().purchases}>
                        {(purchase) => (
                          <li class="flex flex-wrap justify-between gap-2 py-2">
                            <span>
                              {priceByLookupKey(purchase.productLookupKey)?.productName ??
                                purchase.productLookupKey}
                            </span>
                            <span class="text-neutral-400">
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
                  </Panel>
                </div>
              </Show>
            </>
          )}
        </Match>
      </Switch>
    </section>
  )
}
