-- IF NOT EXISTS: the migrator creates the "ai" schema first to hold its journal table.
CREATE SCHEMA IF NOT EXISTS "ai";
--> statement-breakpoint
CREATE TABLE "ai"."usage_events" (
	"id" bigserial PRIMARY KEY NOT NULL,
	"fusionauth_user_id" text NOT NULL,
	"model" text NOT NULL,
	"tier" text NOT NULL,
	"input_tokens" integer NOT NULL,
	"output_tokens" integer NOT NULL,
	"cache_creation_input_tokens" integer DEFAULT 0 NOT NULL,
	"cache_read_input_tokens" integer DEFAULT 0 NOT NULL,
	"cost_estimate_micro_usd" bigint NOT NULL,
	"stop_reason" text,
	"aborted" boolean DEFAULT false NOT NULL,
	"created_at" timestamp with time zone DEFAULT now() NOT NULL
);
--> statement-breakpoint
CREATE INDEX "usage_events_user_created_at_idx" ON "ai"."usage_events" USING btree ("fusionauth_user_id","created_at");