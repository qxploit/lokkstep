// drizzle-kit settings for the gateway's `ai` Postgres schema (assistant
// usage metering). Kept apart from drizzle.config.ts (billing) so each
// schema has its own migrations folder and journal:
//
//   bun run db:generate:ai   writes a new SQL migration into ./drizzle-ai
//                            after a change to src/ai/database/ai.schema.ts
//   bun run db:migrate:ai    applies pending migrations (scripts/migrate-ai.ts)
//
// schemaFilter keeps drizzle-kit away from every other schema; the journal
// lives in ai.__drizzle_migrations, inside the ai schema.
import { defineConfig } from 'drizzle-kit'

export default defineConfig({
  dialect: 'postgresql',
  schema: './src/ai/database/ai.schema.ts',
  out: './drizzle-ai',
  schemaFilter: ['ai'],
  migrations: { schema: 'ai', table: '__drizzle_migrations' },
  // Only needed by commands that talk to the database; `generate` works
  // offline. Never hard-code a real connection string here.
  dbCredentials: { url: process.env.DATABASE_URL ?? '' },
})
