CREATE SCHEMA IF NOT EXISTS "billing";
--> statement-breakpoint
CREATE TABLE "billing"."customers" (
	"fusionauth_user_id" text PRIMARY KEY NOT NULL,
	"stripe_customer_id" text NOT NULL,
	"email" text,
	"created_at" timestamp with time zone DEFAULT now() NOT NULL,
	CONSTRAINT "customers_stripe_customer_id_unique" UNIQUE("stripe_customer_id")
);
--> statement-breakpoint
CREATE TABLE "billing"."processed_webhook_events" (
	"event_id" text PRIMARY KEY NOT NULL,
	"type" text NOT NULL,
	"processed_at" timestamp with time zone DEFAULT now() NOT NULL
);
--> statement-breakpoint
CREATE TABLE "billing"."purchases" (
	"checkout_session_id" text PRIMARY KEY NOT NULL,
	"fusionauth_user_id" text NOT NULL,
	"stripe_customer_id" text NOT NULL,
	"product_lookup_key" text NOT NULL,
	"stripe_price_id" text,
	"stripe_payment_intent_id" text,
	"status" text NOT NULL,
	"amount_total" bigint,
	"currency" text,
	"created_at" timestamp with time zone DEFAULT now() NOT NULL,
	"updated_at" timestamp with time zone DEFAULT now() NOT NULL
);
--> statement-breakpoint
CREATE TABLE "billing"."subscriptions" (
	"stripe_subscription_id" text PRIMARY KEY NOT NULL,
	"fusionauth_user_id" text NOT NULL,
	"stripe_customer_id" text NOT NULL,
	"status" text NOT NULL,
	"price_lookup_key" text,
	"stripe_price_id" text,
	"current_period_end" timestamp with time zone,
	"cancel_at_period_end" boolean DEFAULT false NOT NULL,
	"created_at" timestamp with time zone DEFAULT now() NOT NULL,
	"updated_at" timestamp with time zone DEFAULT now() NOT NULL
);
--> statement-breakpoint
CREATE INDEX "purchases_fusionauth_user_id_idx" ON "billing"."purchases" USING btree ("fusionauth_user_id");--> statement-breakpoint
CREATE INDEX "purchases_stripe_payment_intent_id_idx" ON "billing"."purchases" USING btree ("stripe_payment_intent_id");--> statement-breakpoint
CREATE INDEX "subscriptions_fusionauth_user_id_idx" ON "billing"."subscriptions" USING btree ("fusionauth_user_id");