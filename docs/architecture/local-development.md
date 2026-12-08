# Local development

Use Docker with Compose v2, Bun 1.4.5, Node.js 22.12 or newer for the gateway, and Rust 1.94 or newer. On a fresh checkout, run `bun install --frozen-lockfile` from the repository root. Desktop development also needs the Tauri system dependencies for your OS and CMake and a C++ compiler for its default native AI feature.

## Environment files

From the repository root, create these files once. Keep any existing local configuration.

```powershell
Copy-Item .env.example .env
Copy-Item apps/api/.env.example apps/api/.env
Copy-Item apps/auth/.env.example apps/auth/.env.local
```

- Root `.env` supplies Compose overrides and the core process environment. Set `FUSIONAUTH_ADMIN_PASSWORD` before the first startup. Keep `DATABASE_URL`, `REDIS_URL`, and `FUSIONAUTH_CLIENT_ID` set. Leave `OTEL_EXPORTER_OTLP_ENDPOINT` blank unless you start the `observability` profile. The core uses OTLP/HTTP on `http://localhost:4318`. The root example lists the gRPC port.
- `apps/api/.env` supplies the gateway and its migration scripts. Keep `PORT=3000`, `CORE_API_URL=http://localhost:8080`, and `CORS_ORIGINS=http://localhost:5173` for the default setup.
- `apps/auth/.env.local` supplies the Next.js auth front. Keep `AUTH_COOKIE_DOMAIN` blank for localhost. If you change the FusionAuth client ID in the root file, update it in both app env files. If you change the client secret, also update the auth front.
- The app and marketing site use checked-in defaults. To change app endpoints, set `VITE_API_URL`, `VITE_GATEWAY_URL`, and `VITE_AUTH_URL` in `apps/app/.env.local` as needed. Vite exposes those values to the client, so keep credentials out of them.

Keep local passwords and sandbox keys in untracked env files.

## Start infrastructure

Use the repository root for Compose commands. The `auth` profile starts FusionAuth and its own private Postgres alongside the default Postgres and Redis.

```powershell
docker compose --env-file .env -f docker/docker-compose.yml --profile auth up -d --wait
docker compose --env-file .env -f docker/docker-compose.yml --profile auth ps
```

Omit `--profile auth` for just Postgres and Redis. Add optional services with additional `--profile` flags. Use `--profile all` to start all services. The `aws` and `all` profiles require `LOCALSTACK_AUTH_TOKEN` in the root `.env`. See [Docker services](../../docker/README.md) for container-specific setup.

| Profile | Services | Host ports |
| --- | --- | --- |
| Default | Postgres, Redis, RedisInsight | `5432`, `6379`, `8001` |
| `auth` | FusionAuth and its private Postgres | `9011` |
| `events` | Kafka | `9092` |
| `search` | OpenSearch | `9200`, `9600` published with no listener by default |
| `aws` | LocalStack | `4566` |
| `mail` | Mailpit SMTP and inbox | `1025`, `8025` |
| `observability` | Grafana, OTLP gRPC and HTTP | `3001`, `4317`, `4318` |
| `secrets` | OpenBao | `8200` |

## Start the applications

Start each row in a separate shell, from the indicated directory. On a fresh database, run the gateway migrations before starting its dev server. The core applies its SQLx migrations on startup when `DATABASE_URL` is set.

| Application | Working directory | Commands | URL |
| --- | --- | --- | --- |
| Rust core | Repository root | `bun --env-file=.env run nx run api:serve` | `http://localhost:8080` |
| NestJS gateway | `apps/api` | `bun run db:migrate`, then `bun run dev` | `http://localhost:3000` |
| Auth front | `apps/auth` | `bun run dev` | `http://localhost:3002` |
| SolidJS app | `apps/app` | `bun run dev` | `http://localhost:5173` |
| Marketing site | `web` | `bun run dev` | `http://localhost:3003` |

The core reads process environment variables, which the Bun invocation passes through Nx to Cargo. Check `http://localhost:8080/ready` and `http://localhost:3000/health/core` for readiness and gateway connectivity. GraphiQL is at `http://localhost:8080/graphql`, and the gateway OpenAPI UI is at `http://localhost:3000/docs`.

For the desktop shell, stop any standalone Vite process on port `5173`. Run from `apps/app` in PowerShell to point Tauri at the nested native project. The Tauri configuration starts Vite on port `5173`.

```powershell
$env:TAURI_APP_PATH = (Resolve-Path tauri/src-tauri).Path
$env:TAURI_FRONTEND_PATH = (Get-Location).Path
bun run tauri dev
```

The workspace contains the native library and Android bundle metadata. A complete Android or iOS local workflow is unverified.

## Sign in as the local admin

1. Open `http://localhost:5173` and follow the sign-in flow through the auth front to FusionAuth.
2. Use the `FUSIONAUTH_ADMIN_EMAIL` and `FUSIONAUTH_ADMIN_PASSWORD` values from the root `.env` that seeded the current FusionAuth database.
3. FusionAuth returns through `http://localhost:3002/callback` to the app. Use `localhost` consistently so the callback URLs, allowed origins, and cookies match.

The same credentials work at the FusionAuth admin console, `http://localhost:9011/admin`. Kickstart only runs on an empty FusionAuth database. Changing the local env file alone leaves the existing user and credentials in place.

## Enable billing and server AI

For billing, put a restricted Stripe sandbox key in `apps/api/.env` as `STRIPE_API_KEY`. If the sandbox catalog needs seeding, run `bun run stripe:seed` from `apps/api` with a sandbox key that has the seed permissions. In a separate shell, run `stripe login` and `stripe listen --forward-to localhost:3000/billing/webhooks`. Put the listener's signing secret in `apps/api/.env` as `STRIPE_WEBHOOK_SECRET` and restart the gateway. See [Gateway billing](../../apps/api/BILLING.md) for sandbox permissions and catalog setup.

For server AI, configure `ANTHROPIC_API_KEY` in `apps/api/.env` and apply the AI migration with `bun run db:migrate:ai` if you skipped the combined `bun run db:migrate` command.

## Reset FusionAuth

This deletes local FusionAuth users, registrations, keys, and configuration. The main application Postgres and Redis volumes remain intact. From the repository root, remove the two FusionAuth containers and their volumes, then start the profile to run kickstart again.

```powershell
docker compose --env-file .env -f docker/docker-compose.yml --profile auth rm -s -f fusionauth fusionauth-db
docker volume rm lokkstep_fusionauth-db-data lokkstep_fusionauth-config
docker compose --env-file .env -f docker/docker-compose.yml --profile auth up -d --wait
```

Clear the old browser session or use a private window to sign in again. To stop the full Docker stack and keep its data, run `docker compose --env-file .env -f docker/docker-compose.yml --profile all down`.
