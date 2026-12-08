// Billing feature: Stripe Checkout (subscriptions and one-time purchases),
// Customer Portal, Stripe Tax, and the webhook that keeps the local `billing`
// tables in sync. See apps/api/BILLING.md for the Stripe account setup.
import { Module } from '@nestjs/common'
import { AuthModule } from '../auth/auth.module.js'
import { type BillingConfig, billingConfig } from '../config/billing.config.js'
import { BillingController } from './billing.controller.js'
import { BillingService } from './billing.service.js'
import { BillingConfiguredGuard } from './billing-configured.guard.js'
import { BillingWebhookController } from './billing-webhook.controller.js'
import { BillingWebhookService } from './billing-webhook.service.js'
import { BillingDatabase } from './database/billing-database.js'
import { createStripeClient, STRIPE_CLIENT } from './stripe-client.js'

@Module({
  // AuthModule provides SessionAuthGuard and the token verifier it needs.
  imports: [AuthModule],
  controllers: [BillingController, BillingWebhookController],
  providers: [
    {
      provide: STRIPE_CLIENT,
      inject: [billingConfig.KEY],
      useFactory: (config: BillingConfig) => createStripeClient(config),
    },
    BillingDatabase,
    BillingConfiguredGuard,
    BillingService,
    BillingWebhookService,
  ],
  // The AI module reads the user's plan from the billing tables.
  exports: [BillingDatabase],
})
export class BillingModule {}
