// Guard placed BEFORE SessionAuthGuard on every billing route: when billing
// is switched off (no STRIPE_API_KEY or no DATABASE_URL) the request ends
// with a 503 "billing not configured" right away, whether or not the caller
// is signed in, so the web app can show a clear "not configured yet" state.
import { type CanActivate, Inject, Injectable, ServiceUnavailableException } from '@nestjs/common'
import type Stripe from 'stripe'
import { BillingDatabase } from './database/billing-database.js'
import { STRIPE_CLIENT } from './stripe-client.js'

/** Message of the 503 answer; the web app matches on the status code, not on this text. */
export const BILLING_NOT_CONFIGURED_MESSAGE = 'Billing is not configured on this server.'

@Injectable()
export class BillingConfiguredGuard implements CanActivate {
  constructor(
    @Inject(STRIPE_CLIENT) private readonly stripe: Stripe | null,
    private readonly database: BillingDatabase,
  ) {}

  canActivate(): boolean {
    if (!this.stripe || !this.database.store) {
      throw new ServiceUnavailableException(BILLING_NOT_CONFIGURED_MESSAGE)
    }
    return true
  }
}
