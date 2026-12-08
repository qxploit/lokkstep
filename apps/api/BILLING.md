# Billing (Stripe)

The gateway sells Lokkstep plans with Stripe Checkout, lets customers manage
them in the Stripe Customer Portal, computes tax with Stripe Tax, and keeps a
local copy of subscriptions and purchases in the Postgres schema `billing`,
updated **only by webhooks**.

Without `STRIPE_API_KEY` (or without `DATABASE_URL`) the gateway still starts
and every `/billing/*` route answers `503 Billing is not configured on this
server.`; the web app then shows "Billing is not configured yet".

## Catalog

Plans are billed **per seat** in USD: the subscription quantity is the number
of seats (default 1, adjustable in Checkout and, if enabled, in the Customer
Portal). Prices are found by `lookup_key`, never by price Id.

| Plan                  | Lookup key                  | Amount                              | Notes                                                    |
| --------------------- | --------------------------- | ----------------------------------- | -------------------------------------------------------- |
| Free                  | (none)                      | $0                                  | What a user has without a subscription; no Stripe object |
| Lokkstep Pro          | `lokkstep_pro_monthly`      | $40 / seat / month                  | Monthly only, 30-day free trial on a first subscription  |
| Lokkstep Business     | `lokkstep_business_monthly` | $90 / seat / month                  |                                                          |
| Lokkstep Business     | `lokkstep_business_yearly`  | $960 / seat / year ($80 / month)    |                                                          |
| Lokkstep Max          | `lokkstep_max_monthly`      | $220 / seat / month                 |                                                          |
| Lokkstep Max          | `lokkstep_max_yearly`       | $2,400 / seat / year ($200 / month) |                                                          |
| Lokkstep Setup (TEST) | `lokkstep_setup_once`       | $50 one time                        | **Placeholder, amount not decided**                      |

The list lives in `src/billing/billing-catalog.ts` (lookup keys, trial,
seat limit) and `scripts/stripe-seed.ts` (amounts, names).

## 1. Sandbox and restricted key

Use a Stripe **sandbox** (Dashboard > account menu > Sandboxes), not live mode,
for development. Create a **restricted key** (`rk_test_...`, Developers > API
keys > Create restricted key) with only:

| Resource          | Permission | Used for                                                     |
| ----------------- | ---------- | ------------------------------------------------------------ |
| Customers         | Write      | create the customer on first checkout, check it still exists |
| Checkout Sessions | Write      | create Checkout Sessions                                     |
| Customer portal   | Write      | create Customer Portal sessions                              |
| Prices            | Read       | `GET /billing/plans`, price lookup by lookup key             |
| Products          | Read       | product name and status shown with each plan                 |
| Subscriptions     | Read       | webhook handler re-reads each subscription                   |

The seed script additionally needs **Products: Write** and **Prices: Write**.
Prefer a second restricted key for seeding over widening the app's key.
Never use a secret key (`sk_...`) for the app.

Put the key in `apps/api/.env` (git-ignored), never in code or in
`.env.example`:

```
STRIPE_API_KEY=rk_test_...
```

In production, keep it in the platform's secrets manager, use a separate
live-mode key, and add an IP restriction to it.

## 2. Database

```
bun run db:migrate      # from apps/api; applies drizzle/*.sql to the billing schema
bun run db:generate     # after changing src/billing/database/billing.schema.ts
```

Tables (schema `billing`): `customers`, `subscriptions` (status, price lookup
key, seats, current period end, cancel at period end), `purchases` (one-time,
by Checkout Session), `processed_webhook_events` (idempotency), plus the
migration journal `__drizzle_migrations`. The Rust core's tables are never
touched.

## 3. Catalog in Stripe

```
bun run stripe:seed     # from apps/api, with a sandbox key in apps/api/.env
```

Idempotent: fixed product Ids (`lokkstep_pro`, `lokkstep_business`,
`lokkstep_max`, `lokkstep_setup`) and lookup keys, so re-running creates
nothing. It never edits existing prices: to change an amount, create a new
price in the Dashboard and transfer the lookup key to it. It refuses live keys
because the Setup amount is a placeholder.

Products get tax code `txcd_10000000` and prices `tax_behavior: exclusive`
(tax added on top), overridable with `STRIPE_SEED_TAX_CODE` and
`STRIPE_SEED_TAX_BEHAVIOR`.

## 4. Webhooks (required)

Subscriptions and purchases are recorded only from webhooks, never from the
success page. Locally, forward events with the Stripe CLI:

```
stripe login                       # the CLI uses its own login, not the app key
stripe listen --forward-to localhost:3000/billing/webhooks
```

`stripe listen` prints a signing secret `whsec_...` at start: put it in
`apps/api/.env` as `STRIPE_WEBHOOK_SECRET` and restart the gateway. (Running
`stripe listen` with the app's restricted key fails: it would need the
"Debugging Tools Write" permission, which the app should not have.)

In staging and production, add an endpoint in the Dashboard (Developers >
Webhooks) pointing to `https://<gateway>/billing/webhooks`; its signing secret
is on the endpoint page. Subscribe it to exactly:

```
checkout.session.completed
checkout.session.async_payment_succeeded
checkout.session.async_payment_failed
checkout.session.expired
customer.subscription.created
customer.subscription.updated
customer.subscription.deleted
customer.subscription.paused
customer.subscription.resumed
invoice.paid
invoice.payment_failed
charge.refunded
charge.dispute.created
radar.early_fraud_warning.created
```

How the handler works: the signature is checked on the raw body; each event
Id is stored in `processed_webhook_events` in the same transaction as its
changes, so a redelivered event is applied once and a failed one leaves no
trace (Stripe retries it). Subscriptions are re-read from Stripe on every
event, so out-of-order delivery converges to the real state. One-time
purchases are fulfilled only when `payment_status` is not `unpaid`
(`checkout.session.completed`, then `checkout.session.async_payment_succeeded`
for delayed payment methods). Refunds and disputes mark the purchase; disputes
and early fraud warnings are logged and need a human answer in the Dashboard.
For defence in depth, also allow only Stripe's webhook IP addresses in front
of this endpoint in production.

## 5. Customer Portal

Dashboard > Settings > Billing > Customer portal. Save a configuration, then
check that it lets customers:

- update the **quantity** (seats) of their subscription;
- **switch plans** between Pro, Business and Max, monthly and yearly (add those
  products and prices to the portal's product list);
- cancel, update the payment method and download invoices.

`POST /billing/portal` uses the default configuration.

## 6. Stripe Tax

Checkout Sessions use `automatic_tax: { enabled: true }`, require a billing
address and save it on the customer (`customer_update.address: auto`), and
accept tax Ids for business customers. **Stripe collects no tax, and shows no
error, in any jurisdiction without an active registration.** Turning on
`automatic_tax` alone is not enough.

Setup (Dashboard > Tax): head office address, default tax code and behavior,
then one registration per jurisdiction where Lokkstep is registered with the
tax authority. Adding a registration in Stripe does not register the company
with the authority; decide where to register with a tax advisor. Threshold
monitoring (Tax > Locations > Needs attention) flags places that may need one.

Note on the tax code: `txcd_10000000` (General - Electronically Supplied
Services) is generic and too broad for US state-level taxability; confirm with
the tax advisor whether a more specific software/SaaS code from
https://docs.stripe.com/tax/tax-codes fits better before live sales in the US.

### Current sandbox state

Configured by hand in the sandbox (sandbox settings do not carry over to live
mode; redo all of it there before the first real sale):

- Tax head office: 131 Continental Drive, Suite 305, Newark DE 19713, US.
- Defaults: `tax_behavior` exclusive, tax code `txcd_10000000`.
- Test registrations: Canada, Quebec `province_standard` (QST), and Canada
  `simplified` (GST/HST). No US or other registrations: no tax is collected
  elsewhere.
- Customer Portal default configuration saved (check the quantity and plan
  switching options above).
- Checked in the sandbox: 100.00 CAD to Montreal gives GST 5.00 + QST 9.98 =
  114.98; a 2-seat Lokkstep Business monthly subscription for a Montreal
  address invoiced 180.00 USD + GST 9.00 + QST 17.96 = 206.96 USD.
- The catalog above is seeded (`bun run stripe:seed`).

## Endpoints

| Method and path                                  | Auth             | Purpose                                                                 |
| ------------------------------------------------ | ---------------- | ----------------------------------------------------------------------- |
| `GET /billing/plans`                             | session          | Active catalog prices (cached 60 s)                                     |
| `GET /billing/me`                                | session          | Current subscription (with seats) and purchases, from the local tables  |
| `POST /billing/checkout` `{ lookupKey, seats? }` | session          | Checkout Session URL (subscription or payment mode from the price type) |
| `POST /billing/portal`                           | session          | Customer Portal URL                                                     |
| `POST /billing/webhooks`                         | Stripe signature | Webhook receiver                                                        |

Checkout returns to `<APP_URL>/settings/billing?checkout=success` or
`?checkout=cancel`. A user with a live subscription gets `409` on a new
subscription Checkout and changes plan or seats in the portal instead.

## Before going live

- Live-mode restricted key in a secrets manager, live webhook endpoint and its
  secret, live Customer Portal configuration.
- Live Tax Settings and registrations (see above).
- Decide the Setup product's real amount (or archive it), then remove the
  live-key refusal from the seed script if it is still used.
- Go-live checklist: https://docs.stripe.com/get-started/checklist/go-live
