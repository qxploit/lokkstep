// Typed settings for billing (Stripe) and its database, read from the
// environment under the "billing" namespace (inject with
// @Inject(billingConfig.KEY)).
//
// Every value is optional on purpose: without a Stripe key the gateway still
// starts and the billing endpoints answer 503 "billing not configured", so
// developers who do not work on billing need no Stripe account at all.
// The secrets read here (API key, webhook signing secret, database URL) are
// never logged and never put in error messages.
import { registerAs } from '@nestjs/config'

/** Where the web app runs locally (Vite dev server). */
const DEFAULT_APP_URL = 'http://localhost:5173'

/** Returns the trimmed value, or null when the variable is unset or blank. */
function readOptional(rawValue: string | undefined): string | null {
  const value = rawValue?.trim()
  return value ? value : null
}

/** Parses APP_URL and strips trailing slashes so paths can be appended. */
function parseAppUrl(rawUrl: string | undefined): string {
  const value = rawUrl?.trim() || DEFAULT_APP_URL
  try {
    return new URL(value).toString().replace(/\/+$/, '')
  } catch {
    throw new Error(`APP_URL must be an absolute URL, got "${value}"`)
  }
}

export const billingConfig = registerAs('billing', () => ({
  /**
   * Stripe API key. A restricted key (rk_test_... / rk_live_...) with only
   * the permissions listed in apps/api/BILLING.md is strongly preferred over
   * a full secret key (sk_...). Null means billing is switched off.
   */
  stripeApiKey: readOptional(process.env.STRIPE_API_KEY),
  /**
   * Signing secret of the webhook endpoint (whsec_...), used to check that a
   * webhook really comes from Stripe. Null means webhooks are refused (503).
   */
  stripeWebhookSecret: readOptional(process.env.STRIPE_WEBHOOK_SECRET),
  /**
   * Public URL of the web app. Stripe Checkout and the Customer Portal send
   * the browser back to pages under it.
   */
  appUrl: parseAppUrl(process.env.APP_URL),
  /**
   * Postgres connection string for the `billing` schema. Null means billing
   * cannot store anything, so it is treated as not configured.
   */
  databaseUrl: readOptional(process.env.DATABASE_URL),
}))

/** Shape of the "billing" settings, for constructor injection. */
export type BillingConfig = ReturnType<typeof billingConfig>
