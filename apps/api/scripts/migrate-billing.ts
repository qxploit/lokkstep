// Applies the pending migrations of the `billing` Postgres schema.
//
//   bun run db:migrate        (from apps/api; Bun loads apps/api/.env)
//
// Reads DATABASE_URL. Migrations are the SQL files in apps/api/drizzle,
// written by `bun run db:generate`. The applied ones are recorded in
// billing.__drizzle_migrations, so running this again is a no-op.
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

/** apps/api/drizzle, resolved from this file so the cwd does not matter. */
const migrationsFolder = fileURLToPath(new URL('../drizzle', import.meta.url))

// One connection is enough; NOTICE messages ("already exists") are noise.
const client = postgres(databaseUrl, { max: 1, onnotice: () => {} })
try {
  await migrate(drizzle(client), {
    migrationsFolder,
    migrationsSchema: 'billing',
    migrationsTable: '__drizzle_migrations',
  })
  process.stdout.write('Billing migrations applied (schema "billing").\n')
} catch (error) {
  console.error(`Billing migrations failed: ${(error as Error).message}`)
  process.exitCode = 1
} finally {
  await client.end({ timeout: 5 })
}
