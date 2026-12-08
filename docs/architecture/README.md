# Lokkstep architecture

```mermaid
flowchart LR
    B[Browser] --> W[Public website :3003]
    B --> A[Solid app :5173]
    D[Desktop / Tauri] --> A
    M[Mobile client] -. intended REST client .-> G
    W --> H[Auth front :3002]
    A -->|Sign-in and refresh| H
    A -->|Session, billing, cloud AI| G[NestJS gateway :3000]
    A -->|GraphQL HTTP and WebSocket| C[Rust core :8080]
    G -->|Readiness probe| C
    H <-->|OAuth code and token exchange| F[FusionAuth :9011]
    G -->|JWKS| F
    C -->|JWKS| F
    F --> I[(FusionAuth Postgres)]
    C --> P[(App Postgres :5432)]
    G --> P
    C --> R[(Redis :6379)]
    A -->|Hosted Checkout| S[Stripe]
    G <-->|API and webhooks| S
    C -. optional OTLP .-> O
    subgraph L[Optional local Compose services]
      O[Grafana LGTM]
      K[Kafka / OpenSearch / LocalStack / Mailpit / OpenBao]
    end
```

| Project | Responsibility | Local port |
| --- | --- | --- |
| `web/` | Public Next.js marketing site. | 3003 |
| `apps/auth/` | Next.js OAuth front for sign-in, callbacks, session refresh, and sign-out. | 3002 |
| `apps/app/` | SolidJS Vite app with a session gate, GraphQL client, billing settings, and assistant UI. | 5173 |
| `apps/app/tauri/src-tauri/` | Tauri 2 shell for the Solid UI, with an optional on-device model runtime. | Uses Vite in development |
| `apps/api/` | NestJS gateway for desktop and mobile REST clients. Serves `/me`, billing, cloud AI, and OpenAPI at `/docs`. `/health/core` probes Rust's `/ready`. | 3000 |
| `services/api/` | axum and async-graphql core for workspace data, membership authorization, and event subscriptions. Uses SQLx for Postgres. | 8080 |
| `docker/` | Local Postgres and Redis, plus FusionAuth and other profiled services. | [Port list](local-development.md) |

Both application APIs accept bearer credentials for native clients. The shared Solid UI currently uses browser-style sessions. A standalone mobile client and a complete native PKCE and token storage flow are unverified in this tree.

## Data ownership

| Store | Owner | Data |
| --- | --- | --- |
| App Postgres default schema (`public` with the local search path) | Rust core | `app_meta`, users keyed by FusionAuth subject, workspaces, workspace members, domain events, and `_sqlx_migrations`. |
| App Postgres `billing` | NestJS billing module | Stripe customer mapping, subscriptions, purchases, processed webhook IDs, and its Drizzle migration journal. Stripe supplies payment and subscription state. |
| App Postgres `ai` | NestJS AI module | AI usage events and a separate Drizzle migration journal. |
| Postgres in `fusionauth-db` | FusionAuth | Credentials, identities, application registrations, and OAuth configuration. This separate database has no host port. |
| Redis | Rust core, when configured | Readiness checks and pub/sub fan-out for persisted domain events across core instances. |

The auth front manages browser cookies. The auth front, app, and marketing site have no Postgres migrations.

## Sign-in and session refresh

1. The app calls the gateway's `GET /me` with credentials. The gateway verifies the token's RS256 signature using FusionAuth JWKS and checks issuer, audience, and expiry.
2. When sign-in is required, the app navigates to `/signin?return_to=...` on the auth front. The auth front validates the return origin, sets short-lived HTTP-only cookies for OAuth state and the PKCE verifier, and redirects to FusionAuth with an S256 challenge.
3. FusionAuth authenticates the user and redirects to `/callback`. The auth front checks state and exchanges the code with the verifier server-side. It sets the HTTP-only `lokkstep_session` access-token cookie and, when issued, a separate host-only HTTP-only `lokkstep_refresh` cookie. It rechecks the return origin before redirecting.
4. On a `401` from `/me`, the app tries credentialed `POST /refresh` once. The auth front allows configured app origins and sends the refresh-token grant to FusionAuth. On success it rewrites the session cookie and returns `204`. The app retries `/me` and sends the user to sign-in if the session is still unusable.

## GraphQL

1. urql sends queries and mutations directly to the Rust core as `POST /graphql` using `VITE_API_URL`. The app's health query is public. `GET /graphql` serves GraphiQL.
2. A protected resolver obtains the viewer from a bearer token or eligible session cookie. The core validates FusionAuth's RS256 signature and claims, then applies workspace authorization before accessing Postgres through SQLx. Cross-origin browser cookie calls need credentialed fetch and an allowlisted origin. The current urql HTTP client has no explicit `credentials: 'include'`.
3. Subscriptions use `/graphql/ws`. The core checks browser origins against `CORS_ORIGINS` and accepts credentials from `connection_init` or the upgrade request.

## Stripe Checkout and webhook

1. The app sends `{ lookupKey, seats? }` to the authenticated gateway route `POST /billing/checkout`. The gateway resolves the active price, finds or creates the Stripe customer, selects subscription or payment mode, and returns the hosted Checkout URL. A live subscription blocks a new subscription Checkout with `409`.
2. After Checkout, Stripe sends the browser back to the billing page. The success page waits for `GET /billing/me` to reflect the resulting state.
3. Stripe calls `POST /billing/webhooks`. The gateway verifies the `Stripe-Signature` header over the raw request body. It records the event ID and applies changes in one transaction. Duplicate deliveries are skipped, and a failed transaction leaves the event eligible for retry.
4. The gateway re-fetches subscriptions from Stripe on relevant events and fulfills purchases on qualifying payment events. Refunds and disputes update purchase status. See the [billing runbook](../../apps/api/BILLING.md).

See [local development](local-development.md), [architecture decision records](adr/), and [contributing](../../CONTRIBUTING.md).
