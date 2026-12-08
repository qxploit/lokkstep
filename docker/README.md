# Local services (docker/)

Everything Lokkstep needs to run on a dev machine, in one compose file:
`docker/docker-compose.yml` (compose project name `lokkstep`).

Only **postgres** and **redis** start by default. Every other service sits behind a
[compose profile](https://docs.docker.com/compose/how-tos/profiles/), so it only runs
when you ask for it. That keeps RAM usage low on a 16 GB machine.

All credentials in this folder are **local placeholders**. They are never used
outside this machine. Real secrets never go in git.

## Quick start

Run from the repo root.

```bash
# Default: postgres + redis only
docker compose -f docker/docker-compose.yml up -d

# Add one or more profiles
docker compose -f docker/docker-compose.yml --profile auth up -d
docker compose -f docker/docker-compose.yml --profile events --profile mail up -d

# Everything (needs several GB of RAM)
docker compose -f docker/docker-compose.yml --profile all up -d

# Wait until healthchecks pass
docker compose -f docker/docker-compose.yml --profile auth up -d --wait

# See what is running
docker compose -f docker/docker-compose.yml --profile all ps

# Stop only the extras, keep postgres + redis running
docker compose -f docker/docker-compose.yml stop fusionauth fusionauth-db kafka opensearch localstack mailpit otel-lgtm openbao

# Stop and remove everything (data volumes are kept)
docker compose -f docker/docker-compose.yml --profile all down

# Stop everything AND wipe all data volumes (destructive)
docker compose -f docker/docker-compose.yml --profile all down -v
```

Note: `down` without `--profile` only touches the default services; add
`--profile all` so the profiled containers are removed too.

### Overriding placeholder values

Every variable in the compose file has a working local default, so no `.env` is
required. To change a value (for example the FusionAuth admin password), copy
`.env.example` to `.env` at the repo root, edit it, and pass it to compose:

```bash
docker compose --env-file .env -f docker/docker-compose.yml --profile auth up -d
```

## Services

| Service | Profile | Image | Host ports | What it is for |
|---|---|---|---|---|
| postgres | (default) | `pgvector/pgvector:pg18` | 5432 | Main app database, with pgvector for embeddings |
| redis | (default) | `redis/redis-stack:latest` | 6379, 8001 | Cache, sessions, queues; RedisInsight UI on 8001 |
| fusionauth-db | auth | `postgres:16.16-alpine` | (none) | FusionAuth's own database, separate from the app DB |
| fusionauth | auth | `fusionauth/fusionauth-app:1.72.0` | 9011 | OAuth2 / OIDC login server |
| kafka | events | `apache/kafka:4.4.0` | 9092 | Event streaming, KRaft single node |
| opensearch | search | built from `docker/opensearch/Dockerfile` (`opensearchproject/opensearch:3.10.1` + analysis-icu) | 9200, 9600 | Full text search |
| localstack | aws | `localstack/localstack:2026.11.2` | 4566 | Local AWS: S3, SQS, SNS, SES, DynamoDB, KMS |
| mailpit | mail | `axllent/mailpit:v1.34.1` | 1025, 8025 | Catches all outgoing email |
| otel-lgtm | observability | `grafana/otel-lgtm:0.42.0` | 3001, 4317, 4318 | Traces, logs, metrics in Grafana |
| openbao | secrets | `openbao/openbao:2.7.3` | 8200 | Secrets manager (Vault-compatible API), dev mode |

`--profile all` starts every service in the table.

### postgres (default)
- URL: `postgres://lokkstep:lokkstep@localhost:5432/lokkstep`
- Data: volume `postgres-data`.

### redis (default)
- URL: `redis://localhost:6379`, RedisInsight UI at http://localhost:8001
- Data: volume `redis-data`.

### FusionAuth (profile `auth`)
- Admin UI: http://localhost:9011/admin
- Health: http://localhost:9011/api/status
- Uses its **own** Postgres container (`fusionauth-db`, not published on the host),
  so auth data never mixes with app data.
- On the first start with an empty database, FusionAuth runs
  `docker/fusionauth/kickstart.json`, which creates:
  - the default tenant issuer `http://localhost:9011` (the `iss` claim of every token);
  - an RSA 2048 signing key (RS256, id `9b3c1f7e-4d2a-4c86-a5e1-6f0d2b8c7a01`) used for
    access and id tokens, so other services verify tokens with the public keys at
    http://localhost:9011/.well-known/jwks.json and never need a shared secret;
  - an unrestricted API key, value from `FUSIONAUTH_API_KEY`;
  - an application named **Lokkstep** (id = `FUSIONAUTH_CLIENT_ID`, secret =
    `FUSIONAUTH_CLIENT_SECRET`) with roles `admin` and `user`, authorization code +
    refresh token grants, PKCE required, scope handling policy `Compatibility` (so
    access tokens carry the user's `email`, read by the gateway's `GET /me`; the
    `Strict` default puts only `sub` in them), access tokens valid 15 minutes and
    refresh tokens 30 days, redirect URLs `http://localhost:3002/callback` and
    `http://localhost:5173/auth/callback`;
  - a local admin user (`FUSIONAUTH_ADMIN_EMAIL` / `FUSIONAUTH_ADMIN_PASSWORD`)
    registered to the FusionAuth admin UI and to the Lokkstep app as `admin`.
- Kickstart only runs once. To run it again after changing it (removes only the
  FusionAuth containers and data; postgres and redis keep running):
  `docker compose -f docker/docker-compose.yml --profile auth rm -s -f fusionauth fusionauth-db`
  then `docker volume rm lokkstep_fusionauth-db-data lokkstep_fusionauth-config`.
- Data: volumes `fusionauth-db-data`, `fusionauth-config`.

### Kafka (profile `events`)
- KRaft mode: one node acts as broker and controller, no ZooKeeper.
- From Windows / host tools: `localhost:9092`.
- From another container in this compose project: `kafka:29092`.
- Example: `docker compose -f docker/docker-compose.yml exec kafka /opt/kafka/bin/kafka-topics.sh --bootstrap-server localhost:9092 --list`
- Data: volume `kafka-data`.

### OpenSearch (profile `search`)
- REST API: http://localhost:9200
- Port 9600 is published for the performance analyzer, but nothing listens on it
  in this image by default (the separate analyzer agent is not started). Use the
  REST API on 9200 for health and stats.
- **Security plugin disabled** (plain http, no login). Local only.
- The `analysis-icu` plugin is installed by `docker/opensearch/Dockerfile`; the
  image is built the first time the profile starts (or with `--build`). When you
  bump the OpenSearch version, bump it in both the Dockerfile and the `image:` tag.
- Heap is set to 512 MB (`OPENSEARCH_JAVA_OPTS`).
- If it exits with `max virtual memory areas vm.max_map_count [65530] is too low`,
  run once in PowerShell: `wsl -d docker-desktop sysctl -w vm.max_map_count=262144`.
- Data: volume `opensearch-data`.

### LocalStack (profile `aws`)
- Endpoint for every AWS service: http://localhost:4566
- Health: http://localhost:4566/_localstack/health
- Credentials: `AWS_ACCESS_KEY_ID=test`, `AWS_SECRET_ACCESS_KEY=test`, any region.
- Started services: S3, SQS, SNS, SES, DynamoDB, KMS.
- **Auth token required.** Current LocalStack images refuse to start without a
  `LOCALSTACK_AUTH_TOKEN` (container exits with code 55, "License activation
  failed"). Create a LocalStack account at https://app.localstack.cloud, copy your
  auth token into your local, untracked `.env` as `LOCALSTACK_AUTH_TOKEN`, and start
  with `--env-file .env`. Never commit the token.
- Data: volume `localstack-data` (`PERSISTENCE=1`).

### Mailpit (profile `mail`)
- SMTP: `localhost:1025` (no TLS, any login accepted)
- Web inbox: http://localhost:8025
- Data: volume `mailpit-data`.

### Grafana LGTM (profile `observability`)
- OTLP gRPC: `localhost:4317`, OTLP HTTP: http://localhost:4318
- Grafana: http://localhost:3001 (login `admin` / `admin`). Container port 3000 is
  mapped to 3001 so it does not clash with dev servers.
- Loki (logs), Tempo (traces) and Prometheus (metrics) are preconfigured in Grafana.
- Data: volume `otel-lgtm-data`.

### OpenBao (profile `secrets`)
- API and UI: http://localhost:8200, root token = `BAO_TOKEN`
  (default `lokkstep-local-root-token`).
- **Dev mode**: already unsealed, KV v2 mounted at `secret/`, storage in memory.
  Everything is lost when the container stops. Never use dev mode outside this machine.
- Example: `curl -H "X-Vault-Token: $BAO_TOKEN" http://localhost:8200/v1/sys/health`

## Rough RAM use

| Profile | Approx. RAM |
|---|---|
| default (postgres + redis) | ~0.3 GB |
| auth | ~1 GB |
| events | ~0.6 GB |
| search | ~1 GB |
| aws | ~0.4 GB |
| mail | ~0.05 GB |
| observability | ~0.8 GB |
| secrets | ~0.1 GB |

Start only what the task at hand needs, and stop it afterwards.
