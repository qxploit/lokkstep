// The one Stripe client of the gateway.
//
// A client instance is created with the key and passed around through
// dependency injection; the SDK's deprecated global-key pattern is never
// used. When STRIPE_API_KEY is not set the provider yields null and every
// billing endpoint answers 503 (see BillingConfiguredGuard).
import Stripe from 'stripe'
import type { BillingConfig } from '../config/billing.config.js'

/** Injection token of the Stripe client (Stripe | null). */
export const STRIPE_CLIENT = Symbol('STRIPE_CLIENT')

/**
 * API version the code is written against. Pinned explicitly so a Stripe
 * account default or an SDK upgrade can never silently change the shape of
 * the objects this code reads (for example where current_period_end lives).
 */
export const STRIPE_API_VERSION = '2026-11-18.endive'

/** Retries for network errors and 409/5xx answers (Stripe makes them safe with idempotency keys). */
const STRIPE_MAX_NETWORK_RETRIES = 2

/** Builds the Stripe client from the billing settings, or null when no key is set. */
export function createStripeClient(config: BillingConfig): Stripe | null {
  if (!config.stripeApiKey) return null
  return new Stripe(config.stripeApiKey, {
    apiVersion: STRIPE_API_VERSION,
    maxNetworkRetries: STRIPE_MAX_NETWORK_RETRIES,
    appInfo: { name: 'Lokkstep API gateway' },
  })
}
