<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://raw.githubusercontent.com/qxploit/lokkstep/main/brand/keystone/logos/logo-dark.svg">
    <img src="https://raw.githubusercontent.com/qxploit/lokkstep/main/brand/keystone/logos/logo-light.svg" alt="Lokkstep" width="260">
  </picture>
</p>

<p align="center">
  <strong>The all-in-one platform to start and run a company online.</strong><br>
  Workspace, native AI, company management and cloud, in one place.
</p>

<p align="center">
  <a href="LICENSE"><img alt="License: AGPL-3.0" src="https://img.shields.io/badge/license-AGPL--3.0-8A3C0E"></a>
  <img alt="Status: early development" src="https://img.shields.io/badge/status-early%20development-FFC06A">
</p>

---

> **Status: early development.** Lokkstep is being built in the open. The
> foundations below work locally today; most product modules are still on the
> roadmap. Nothing here is production ready yet.

## What Lokkstep is

One app for everything a company runs on, from the day it is founded:

| Pillar | What it covers | Status |
|---|---|---|
| **Workspace** | Tasks and projects, chat, docs, email, calendar, CRM, search | Foundation built, modules in progress |
| **Native AI** | An assistant in every module, running on your own hardware (Apple Silicon, NVIDIA, AMD, mobile) or in the cloud, and your own AI keys | Server AI and on-device engine built |
| **Company** | HR, payroll, company directory, roles and job positions | Planned |
| **Cloud** | Incorporation, domains, professional email, app hosting, databases, cloud desktops | Planned |
| **Workstation** | A branded mini PC kit with badge sign-in for employers | Planned |

## What works today

- **Sign-in**: OAuth 2.0 with PKCE, RS256 tokens verified by every service, silent session refresh.
- **Workspaces**: personal workspace on first sign-in, members and roles (owner, admin, member), named permissions, real-time updates over WebSocket.
- **Billing**: per-seat subscriptions and one-time purchases with tax, customer portal, signed and idempotent webhooks.
- **AI**: streaming assistant with per-plan usage quotas; on-device inference with hardware detection and GPU acceleration (measured on a GTX 1650: 35.5 tokens/s on a 4B model with Vulkan, 5.4x the CPU).
- **Design system**: the Keystone identity, shared design tokens for every app.

## Stack

| Layer | Technology |
|---|---|
| Monorepo | Nx, Bun workspaces, Cargo workspace |
| Core | Rust, axum, async-graphql, sqlx |
| Gateway | NestJS (desktop and mobile clients, billing, AI) |
| App | SolidJS, Vite, Tailwind CSS 4, Tauri 2 (desktop, then mobile) |
| Website and sign-in | Next.js, React |
| Data | PostgreSQL with pgvector, Redis |
| Identity | FusionAuth (OIDC) |
| On-device AI | llama.cpp with CPU, Metal, CUDA, Vulkan and ROCm backends |

## Repository layout

```
services/api/      Rust core: GraphQL API, identity checks, workspaces, real time
apps/api/          NestJS gateway: billing, AI, desktop and mobile entry point
apps/app/          The Lokkstep app (SolidJS), with its Tauri desktop shell
apps/auth/         Sign-in front
web/               Public website
packages/tokens/   Design tokens generated from the brand kit
brand/keystone/    Brand kit: logos, icons, illustrations, guides
docker/            Local services (Postgres, Redis, FusionAuth and more)
docs/              Architecture, decision records, specifications
```

## Getting started

Requirements: Bun 1.4+, Rust (the pinned toolchain installs itself), Docker.

```sh
bun install
cp .env.example .env
docker compose -f docker/docker-compose.yml up -d     # Postgres and Redis
```

The full guide, with every service, port and sign-in step, is in
[docs/architecture/local-development.md](docs/architecture/local-development.md).

## Documentation

- [Architecture overview](docs/architecture/README.md) and [decision records](docs/architecture/adr/)
- [Specifications](docs/specs/README.md) for the next modules
- [Changelog](CHANGELOG.md): every change, as it lands
- [Contributing](CONTRIBUTING.md)

## License

Lokkstep is free software under the [GNU Affero General Public License v3.0](LICENSE).
If you run a modified version as a network service, the AGPL requires you to
offer its source code to your users. Commercial licenses without the AGPL
obligations are available from Lokkstep, Inc. (see [NOTICE](NOTICE)).

## Security

Please do not open public issues for security problems. Report them privately
through GitHub's "Report a vulnerability" button on this repository.
