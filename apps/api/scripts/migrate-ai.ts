// Applies the pending migrations of the `ai` Postgres schema.
//
//   bun run db:migrate:ai     (from apps/api; Bun loads apps/api/.env)
//
// Reads DATABASE_URL. Migrations are the SQL files in apps/api/drizzle-ai,
// written by `bun run db:generate:ai`. Applied ones are recorded in
// ai.__drizzle_migrations, so running this again is a no-op.
// The connection string is never printed: it contains the password.
import { fileURLToPath } from 'node:url'
import { drizzle } from 'drizzle-orm/postgres-js'
import { migrate } from 'drizzle-orm/postgres-js/migrator'
import postgres from 'postgres'

const databaseUrl = process.env.DATABASE_URL?.trim()
if (!databaseUrl) {
  console.error('DATABASE_URL is not set. Put it in apps/api/.env (see .env.example).')
  process.exit(1)
}

/** apps/api/drizzle-ai, resolved from this file so the cwd does not matter. */
const migrationsFolder = fileURLToPath(new URL('../drizzle-ai', import.meta.url))

const client = postgres(databaseUrl, { max: 1, onnotice: () => {} })
try {
  await migrate(drizzle(client), {
    migrationsFolder,
    migrationsSchema: 'ai',
    migrationsTable: '__drizzle_migrations',
  })
  process.stdout.write('AI migrations applied (schema "ai").\n')
} catch (error) {
  console.error(`AI migrations failed: ${(error as Error).message}`)
  process.exitCode = 1
} finally {
  await client.end({ timeout: 5 })
}
