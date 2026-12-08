// drizzle-kit settings for the gateway's `billing` Postgres schema.
//
//   bun run db:generate   writes a new SQL migration into ./drizzle after a
//                         change to src/billing/database/billing.schema.ts
//   bun run db:migrate    applies pending migrations (scripts/migrate-billing.ts)
//
// Only the `billing` schema is managed here. The Rust core owns its tables
// through sqlx migrations; schemaFilter keeps drizzle-kit away from them.
// The migration journal lives in billing.__drizzle_migrations, also inside
// the billing schema, so nothing is created in `public` or a `drizzle` schema.
import { defineConfig } from 'drizzle-kit'

export default defineConfig({
  dialect: 'postgresql',
  schema: './src/billing/database/billing.schema.ts',
  out: './drizzle',
  schemaFilter: ['billing'],
  migrations: { schema: 'billing', table: '__drizzle_migrations' },
  // Only needed by commands that talk to the database (push, pull, studio);
  // `generate` works offline. Never hard-code a real connection string here.
  dbCredentials: { url: process.env.DATABASE_URL ?? '' },
})
