CREATE TABLE "ai"."provider_keys" (
	"id" uuid PRIMARY KEY NOT NULL,
	"owner_user_id" text NOT NULL,
	"workspace_id" uuid,
	"provider" text NOT NULL,
	"label" text NOT NULL,
	"ciphertext" "bytea" NOT NULL,
	"iv" "bytea" NOT NULL,
	"auth_tag" "bytea" NOT NULL,
	"wrapped_data_key" "bytea" NOT NULL,
	"key_version" text NOT NULL,
	"last_four" text NOT NULL,
	"created_at" timestamp with time zone DEFAULT now() NOT NULL,
	"last_used_at" timestamp with time zone,
	"revoked_at" timestamp with time zone
);
--> statement-breakpoint
ALTER TABLE "ai"."usage_events" ADD COLUMN "byo" boolean DEFAULT false NOT NULL;--> statement-breakpoint
ALTER TABLE "ai"."usage_events" ADD COLUMN "provider" text DEFAULT 'anthropic' NOT NULL;--> statement-breakpoint
ALTER TABLE "ai"."usage_events" ADD COLUMN "provider_key_id" uuid;--> statement-breakpoint
CREATE INDEX "provider_keys_owner_idx" ON "ai"."provider_keys" USING btree ("owner_user_id");--> statement-breakpoint
CREATE INDEX "provider_keys_workspace_idx" ON "ai"."provider_keys" USING btree ("workspace_id");