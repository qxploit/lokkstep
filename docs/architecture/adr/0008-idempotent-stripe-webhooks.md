# 0008 Keep Stripe billing in the gateway

## Context

Stripe can retry and reorder webhook deliveries. Checkout redirects provide a user-facing result page, while payment and subscription updates arrive asynchronously.

## Decision

Create Stripe Checkout and Customer Portal sessions in the NestJS gateway. Store the billing read model in the gateway-owned `billing` schema. Verify webhook signatures against the raw request body. Record the event ID and apply its database changes in one transaction. Re-read subscription state from Stripe when processing subscription updates.

## Consequences

A duplicate delivery skips its database effects. A failed transaction rolls back the event ID and changes so Stripe can retry. The client may see a delay between Checkout returning and the local subscription or purchase appearing.

Sources [billing notes](../../../apps/api/BILLING.md), [webhook handler](../../../apps/api/src/billing/billing-webhook.service.ts).
