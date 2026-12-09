# 06 - Lokkstep Cloud: domains, DNS, TLS and email

Status: ready for implementation once phase 1 and spec 01 tasks R1 to R3
are merged. Payments need the gateway billing module (exists); envelope
encryption and `module_audit_log` come from spec 04 AU6 and AU1 (built by
CL1 with the same shapes if this spec starts first).
Conventions: see [README.md](README.md).

This is the first **Lokkstep Cloud** module. Everything that talks to an
outside provider sits behind an adapter so the provider can change without
touching the rest. Regulatory periods quoted here (ICANN policies) are
**configuration values with defaults that task CL1 must confirm against the
current ICANN policy texts and the chosen registrar's reseller agreement**
before launch; the code never hard-codes them.

## 1. Goals

1. **Domain search** with availability, suggestions, premium detection and
   live prices for registration, renewal and transfer.
2. **Registration, transfer in, renewal** (manual and automatic), restore
   when the registry allows it, transfer out with auth codes, through a
   **registrar reseller API behind a provider-neutral adapter**. The first
   adapter targets an established reseller platform (Q1).
3. **DNS zones and records editor** with validation, history and undo,
   templates (built-in and workspace), import and export of zone files,
   and desired-state sync to an authoritative DNS provider adapter.
4. **Automatic TLS** (ACME) for custom hostnames that point at Lokkstep
   services, issued and renewed without user action.
5. **Professional email**: mail domains, mailboxes, aliases, forwards,
   catch-all, through a **white-label mail provider adapter**, with
   **SPF, DKIM and DMARC** records created and verified automatically.
6. **Prepaid reseller balance management**: reservations, captures,
   reconciliation with the provider, low-balance alerts, never placing an
   order the balance cannot cover.
7. **Pricing with margin computed from provider costs plus fees** (payment
   processing, registry and ICANN fees, FX buffer, margin rules), refreshed
   automatically, never hard-coded; every quote shows "customer pays" and,
   for staff, "Lokkstep keeps".
8. **WHOIS privacy** on by default where the TLD allows it.
9. **ICANN reseller obligations**: registrant verification tracking, data
   accuracy, renewal reminders, transfer locks and auth codes, the required
   registrant notices, abuse contact and handling, record keeping.
10. **Abuse handling**: public reports, staff triage, suspensions of DNS,
    mail or the domain, fraud controls on purchases.
11. **One AWS account per customer workspace** (for later hosting),
    provisioned on demand with guardrails.

## 2. Non-goals (this version)

- Web hosting, object storage, databases or compute for customers (the
  AWS account is created and guarded; products come later).
- Becoming an ICANN-accredited registrar; Lokkstep is a reseller.
- Secondary-market buying (aftermarket, backorders, auctions).
- DNSSEC signing management beyond what the DNS provider offers as an
  on/off switch (Q6).
- Email features beyond the provider's (no Lokkstep-built mail server,
  spam filter or webmail; webmail opens the provider's white-label UI by
  single sign-on when supported).
- Reselling to sub-resellers (customers reselling domains to others).
- Bulk portfolio tools beyond multi-select actions (bulk transfer of more
  than 50 domains at once).

## 3. User stories

| # | As | I want to | So that |
| --- | --- | --- | --- |
| U1 | founder | search "lokkstep" and see which TLDs are free with their yearly and renewal prices | I pick a name with known costs |
| U2 | founder | buy `acme.com` for 2 years with privacy and auto-renew in one checkout | the company has its domain in minutes |
| U3 | owner | transfer my existing domain in with its auth code | everything is managed in one place |
| U4 | admin | add an A record and a CNAME with live validation, and undo a mistake | DNS changes are safe |
| U5 | admin | apply the "Lokkstep Mail" template | MX, SPF, DKIM and DMARC are right without reading guides |
| U6 | admin | create `ana@acme.com` and an alias `hello@acme.com` that delivers to Ana and Ben | the team has professional email |
| U7 | admin | see that SPF, DKIM and DMARC are verified (green) or what is missing | mail is delivered |
| U8 | owner | get reminders before expiry and an auto-renew charge 30 days before | I never lose a domain |
| U9 | owner | get the auth code to move a domain away | I am never locked in |
| U10 | admin | point `docs.acme.com` at Lokkstep and get HTTPS automatically | public pages use our domain |
| U11 | registrant | receive and complete the registrant email verification, and see a banner until done | the domain is not suspended |
| U12 | anyone | report a phishing site on a Lokkstep-managed domain | abuse is handled |
| U13 | staff | see the reseller balance, reservations and a low-balance alert | orders never fail for lack of funds |
| U14 | staff | change the margin rule for `.io` and preview client price versus what we keep | pricing stays profitable and honest |
| U15 | owner | enable cloud hosting later and have a dedicated AWS account created for my workspace | my resources are isolated |

## 4. Concepts and rules

- **Customer**: a workspace. Purchases are paid by the workspace's billing
  customer in the gateway billing module (Q2: today billing customers are
  per user; this spec uses the workspace owner's billing customer until
  workspace billing exists).
- **Providers** (adapters, `services/api/src/cloud/providers/`):

  | Trait | Purpose | First implementation |
  | --- | --- | --- |
  | `RegistrarProvider` | availability, prices, register, renew, transfer, contacts, privacy, locks, auth codes, nameservers, registrant verification status, balance | the chosen reseller platform (Q1) |
  | `DnsProvider` | zones, record sets, nameserver names, DNSSEC toggle (optional) | chosen in CL4 (Q5) |
  | `MailProvider` | mail domains, mailboxes, aliases, forwards, quotas, DKIM keys, webmail SSO | chosen white-label provider (Q3) |
  | `AcmeClient` | ACME orders and challenges | an RFC 8555 client crate chosen in CL6, Let's Encrypt as CA (Q7 for a backup CA) |
  | `CloudAccountProvider` | per-customer cloud account creation and guardrails | AWS Organizations |
  | `FxRateSource` | currency conversion for pricing | chosen in CL3 (Q8) |

  Each provider has a **mock implementation** used in tests and local
  development (`CLOUD_PROVIDER=mock`), with deterministic scenarios
  (available, taken, premium, failure, slow).
- **Domain names** are stored in ASCII (punycode A-labels), lowercase;
  displayed in Unicode (U-labels) with a homograph warning when scripts
  mix (UTS #39 confusable check). The TLD catalog (`cloud_tlds`) lists what
  the registrar supports, with rules from the provider (years, transfer
  rules, privacy allowed, local presence requirements).
- **Orders** are the only way money and provider actions meet: quote ->
  customer payment -> balance reservation -> provider action -> capture
  or release and refund. Domain state never changes without an order or a
  provider sync.
- **Prices** (section 9) come from the price book (provider costs + fee
  and margin rules), recomputed daily and on demand; a quote is valid 15
  minutes and re-checked against the provider before ordering.
- **Source of truth**: Lokkstep's database holds the desired DNS records
  and mail configuration; reconcilers push them to providers and report
  drift. For domain registration data the **provider (registrar) is the
  source of truth**; a sync job refreshes local copies.
- **Platform staff**: Lokkstep employees with `platform_staff` rows hold
  platform permissions (`platform:cloud_ops`, `platform:pricing`,
  `platform:abuse`) checked by `PlatformAuthorizer`, outside workspace
  RBAC. Staff actions on customer resources are audited and the customer
  sees them in the domain activity ("Lokkstep support suspended DNS:
  abuse report #123").

## 5. Data model (Postgres DDL)

Migrations: `cloud_core` (CL1), `cloud_pricing` (CL3), `cloud_dns` (CL4),
`cloud_mail` (CL5), `cloud_tls` (CL6), `cloud_abuse` (CL8),
`cloud_accounts` (CL10).

```sql
-- Cloud core: platform staff, TLD catalog, contacts, domains, orders,
-- reseller balance.

CREATE TABLE platform_staff (
    user_id     TEXT PRIMARY KEY REFERENCES users(id) ON DELETE CASCADE,
    -- 'cloud_ops' | 'pricing' | 'abuse' | 'support_read'
    roles       TEXT[] NOT NULL,
    granted_by  TEXT REFERENCES users(id),
    granted_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
    revoked_at  TIMESTAMPTZ
);

CREATE TABLE cloud_tlds (
    tld             TEXT PRIMARY KEY CHECK (tld ~ '^[a-z0-9-]+(\.[a-z0-9-]+)*$'),  -- 'com', 'co.uk', 'xn--p1ai'
    provider        TEXT NOT NULL,
    enabled         BOOLEAN NOT NULL DEFAULT false,      -- staff switch
    min_years       SMALLINT NOT NULL DEFAULT 1,
    max_years       SMALLINT NOT NULL DEFAULT 10,
    privacy_allowed BOOLEAN NOT NULL DEFAULT true,
    transfer_requires_auth_code BOOLEAN NOT NULL DEFAULT true,
    supports_restore BOOLEAN NOT NULL DEFAULT true,
    -- Registry requirements from the provider (local presence, extra fields).
    requirements    JSONB NOT NULL DEFAULT '{}'::jsonb,
    -- Grace and redemption periods reported by the provider, in days.
    renew_grace_days SMALLINT,
    redemption_days  SMALLINT,
    synced_at       TIMESTAMPTZ NOT NULL DEFAULT now()
);

-- Registrant and other contacts. Personal data is encrypted (envelope);
-- only the country, the organisation flag and verification state are clear.
CREATE TABLE domain_contacts (
    id              UUID PRIMARY KEY DEFAULT uuidv7(),
    workspace_id    UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    label           TEXT NOT NULL CHECK (char_length(label) BETWEEN 1 AND 80),
    is_organization BOOLEAN NOT NULL,
    country_code    CHAR(2) NOT NULL,
    -- JSON {first_name, last_name, organization, email, phone, address1,
    -- address2, city, state, postal_code, extra: {...}} encrypted.
    wrapped_dek     BYTEA NOT NULL,
    ciphertext      BYTEA NOT NULL,
    kek_id          TEXT NOT NULL,
    -- SHA-256 of the lowercased email, to find contacts by email without decrypting.
    email_sha256    BYTEA NOT NULL,
    -- Provider contact handle once created there.
    provider_handle TEXT,
    email_verified_at TIMESTAMPTZ,
    created_by      TEXT REFERENCES users(id) ON DELETE SET NULL,
    created_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    deleted_at      TIMESTAMPTZ,
    UNIQUE (workspace_id, id)
);
CREATE INDEX domain_contacts_ws ON domain_contacts (workspace_id) WHERE deleted_at IS NULL;

CREATE TYPE domain_status AS ENUM (
    'pending_payment', 'registering', 'transfer_pending', 'active',
    'expired', 'redemption', 'transferred_out', 'deleted', 'failed', 'suspended');
CREATE TYPE registrant_verification_status AS ENUM ('not_required', 'pending', 'verified', 'suspended');

CREATE TABLE domains (
    id                UUID PRIMARY KEY DEFAULT uuidv7(),
    workspace_id      UUID NOT NULL REFERENCES workspaces(id) ON DELETE RESTRICT,
    name_ascii        TEXT NOT NULL CHECK (name_ascii ~ '^[a-z0-9-]+(\.[a-z0-9-]+)+$'),
    name_unicode      TEXT NOT NULL,
    tld               TEXT NOT NULL REFERENCES cloud_tlds(tld),
    provider          TEXT NOT NULL,
    provider_domain_id TEXT,
    status            domain_status NOT NULL,
    status_reason     TEXT,
    registered_at     TIMESTAMPTZ,
    expires_at        TIMESTAMPTZ,
    auto_renew        BOOLEAN NOT NULL DEFAULT true,
    privacy_enabled   BOOLEAN NOT NULL DEFAULT true,
    -- Registrar lock (clientTransferProhibited).
    transfer_lock     BOOLEAN NOT NULL DEFAULT true,
    -- Policy lock end (no transfer out until then: after registration,
    -- transfer in, or change of registrant; durations are configuration).
    policy_lock_until TIMESTAMPTZ,
    registrant_contact_id UUID,
    admin_contact_id  UUID,
    tech_contact_id   UUID,
    billing_contact_id UUID,
    registrant_verification registrant_verification_status NOT NULL DEFAULT 'not_required',
    registrant_verification_deadline TIMESTAMPTZ,
    -- 'lokkstep' (zone hosted here) or 'custom' with nameservers below.
    dns_mode          TEXT NOT NULL DEFAULT 'lokkstep' CHECK (dns_mode IN ('lokkstep', 'custom')),
    custom_nameservers TEXT[] NOT NULL DEFAULT '{}',
    -- Staff suspension flags (abuse): independent switches.
    dns_suspended_at  TIMESTAMPTZ,
    mail_suspended_at TIMESTAMPTZ,
    registry_hold_at  TIMESTAMPTZ,
    is_premium        BOOLEAN NOT NULL DEFAULT false,
    last_synced_at    TIMESTAMPTZ,
    created_at        TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at        TIMESTAMPTZ NOT NULL DEFAULT now(),
    version           INTEGER NOT NULL DEFAULT 1,
    UNIQUE (workspace_id, id),
    FOREIGN KEY (workspace_id, registrant_contact_id) REFERENCES domain_contacts (workspace_id, id),
    FOREIGN KEY (workspace_id, admin_contact_id) REFERENCES domain_contacts (workspace_id, id),
    FOREIGN KEY (workspace_id, tech_contact_id) REFERENCES domain_contacts (workspace_id, id),
    FOREIGN KEY (workspace_id, billing_contact_id) REFERENCES domain_contacts (workspace_id, id)
);
-- A live domain belongs to exactly one workspace.
CREATE UNIQUE INDEX domains_name_live ON domains (name_ascii)
    WHERE status NOT IN ('transferred_out', 'deleted', 'failed');
CREATE INDEX domains_ws ON domains (workspace_id, name_ascii);
CREATE INDEX domains_expiry ON domains (expires_at) WHERE status IN ('active', 'expired');
CREATE INDEX domains_verification ON domains (registrant_verification_deadline)
    WHERE registrant_verification = 'pending';

-- Activity of a domain (customer-visible), including staff actions.
CREATE TABLE domain_events_log (
    id          UUID PRIMARY KEY DEFAULT uuidv7(),
    workspace_id UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    domain_id   UUID NOT NULL REFERENCES domains(id) ON DELETE CASCADE,
    kind        TEXT NOT NULL,             -- 'registered', 'renewed', 'privacy_changed', 'staff_suspended_dns'...
    actor_user_id TEXT,
    actor_is_staff BOOLEAN NOT NULL DEFAULT false,
    details     JSONB NOT NULL DEFAULT '{}'::jsonb,
    created_at  TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX domain_events_log_domain ON domain_events_log (domain_id, created_at DESC);

CREATE TYPE cloud_order_kind AS ENUM
    ('register', 'renew', 'transfer_in', 'restore', 'mailbox_subscription', 'privacy');
CREATE TYPE cloud_order_status AS ENUM (
    'quoted', 'awaiting_payment', 'paid', 'awaiting_funds', 'provisioning',
    'completed', 'failed', 'refund_pending', 'refunded', 'canceled', 'expired');

CREATE TABLE cloud_orders (
    id               UUID PRIMARY KEY DEFAULT uuidv7(),
    workspace_id     UUID NOT NULL REFERENCES workspaces(id) ON DELETE RESTRICT,
    kind             cloud_order_kind NOT NULL,
    status           cloud_order_status NOT NULL DEFAULT 'quoted',
    status_reason    TEXT,
    domain_id        UUID REFERENCES domains(id),
    domain_name_ascii TEXT,
    years            SMALLINT CHECK (years BETWEEN 1 AND 10),
    -- Frozen quote (section 9): every input and the result, for audit.
    quote            JSONB NOT NULL,
    currency         CHAR(3) NOT NULL,
    customer_price_minor BIGINT NOT NULL CHECK (customer_price_minor >= 0),   -- tax excluded
    provider_cost_minor  BIGINT NOT NULL,          -- in provider currency
    provider_currency    CHAR(3) NOT NULL,
    quote_expires_at TIMESTAMPTZ NOT NULL,
    -- Gateway billing references (Checkout session / PaymentIntent / invoice).
    payment_ref      TEXT,
    paid_at          TIMESTAMPTZ,
    provider_order_ref TEXT,
    -- Idempotency key sent to the provider (order id based, stable on retries).
    provider_idempotency_key TEXT NOT NULL,
    attempts         SMALLINT NOT NULL DEFAULT 0,
    next_attempt_at  TIMESTAMPTZ,
    refund_ref       TEXT,
    created_by       TEXT REFERENCES users(id) ON DELETE SET NULL,
    created_at       TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at       TIMESTAMPTZ NOT NULL DEFAULT now(),
    completed_at     TIMESTAMPTZ
);
CREATE INDEX cloud_orders_ws ON cloud_orders (workspace_id, created_at DESC);
CREATE INDEX cloud_orders_work ON cloud_orders (next_attempt_at)
    WHERE status IN ('paid', 'awaiting_funds', 'provisioning', 'refund_pending');
CREATE UNIQUE INDEX cloud_orders_payment ON cloud_orders (payment_ref) WHERE payment_ref IS NOT NULL;

-- Prepaid balance at each reseller account.
CREATE TABLE reseller_accounts (
    id              UUID PRIMARY KEY DEFAULT uuidv7(),
    provider        TEXT NOT NULL UNIQUE,
    currency        CHAR(3) NOT NULL,
    -- Last balance read from the provider.
    provider_balance_minor BIGINT NOT NULL DEFAULT 0,
    -- Sum of open reservations (local).
    reserved_minor  BIGINT NOT NULL DEFAULT 0 CHECK (reserved_minor >= 0),
    -- Orders wait (awaiting_funds) when available - cost < safety buffer.
    safety_buffer_minor BIGINT NOT NULL DEFAULT 0,
    low_balance_threshold_minor BIGINT NOT NULL DEFAULT 0,
    last_synced_at  TIMESTAMPTZ,
    updated_at      TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE TYPE reseller_ledger_kind AS ENUM ('reserve', 'capture', 'release', 'top_up', 'adjustment', 'provider_refund');
CREATE TABLE reseller_balance_ledger (
    id              UUID PRIMARY KEY DEFAULT uuidv7(),
    reseller_account_id UUID NOT NULL REFERENCES reseller_accounts(id),
    kind            reseller_ledger_kind NOT NULL,
    amount_minor    BIGINT NOT NULL,          -- signed: reserve/capture negative
    order_id        UUID REFERENCES cloud_orders(id),
    note            TEXT,
    actor_user_id   TEXT,                    -- staff for top_up / adjustment
    created_at      TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX reseller_ledger_account ON reseller_balance_ledger (reseller_account_id, created_at DESC);
-- One open reservation per order.
CREATE UNIQUE INDEX reseller_ledger_reserve ON reseller_balance_ledger (order_id) WHERE kind = 'reserve';

-- Renewal reminders sent (dedupe), and other required notices.
CREATE TABLE domain_notices_sent (
    domain_id   UUID NOT NULL REFERENCES domains(id) ON DELETE CASCADE,
    notice      TEXT NOT NULL,              -- 'renewal_30d', 'renewal_7d', 'expired_post', 'verification_reminder'...
    period_key  TEXT NOT NULL,              -- e.g. expiry date, so each cycle sends again
    sent_at     TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (domain_id, notice, period_key)
);
```

```sql
-- Pricing: price book from provider costs, and rules.

CREATE TYPE price_action AS ENUM ('register', 'renew', 'transfer', 'restore', 'privacy', 'mailbox_month', 'dns_zone_month');

-- Provider costs as read from the provider (one row per tld/action/year count).
CREATE TABLE provider_costs (
    provider        TEXT NOT NULL,
    product         TEXT NOT NULL,           -- tld ('com') or 'mail:basic', 'dns:zone'
    action          price_action NOT NULL,
    years           SMALLINT NOT NULL DEFAULT 1,
    currency        CHAR(3) NOT NULL,
    cost_minor      BIGINT NOT NULL CHECK (cost_minor >= 0),
    -- Pass-through fees reported separately by the provider (ICANN, registry), if any.
    pass_through_minor BIGINT NOT NULL DEFAULT 0,
    fetched_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (provider, product, action, years)
);

-- Margin and fee rules; the most specific matching rule wins
-- (product + action > product > action > default).
CREATE TABLE pricing_rules (
    id              UUID PRIMARY KEY DEFAULT uuidv7(),
    product         TEXT,                    -- NULL = any
    action          price_action,            -- NULL = any
    margin_pct      NUMERIC(6,4) NOT NULL CHECK (margin_pct >= 0 AND margin_pct < 0.9),
    min_margin_minor BIGINT NOT NULL CHECK (min_margin_minor >= 0),   -- in the sale currency
    rounding        TEXT NOT NULL DEFAULT 'up_0_01' CHECK (rounding IN ('up_0_01', 'up_0_49_0_99', 'up_1_00')),
    active          BOOLEAN NOT NULL DEFAULT true,
    note            TEXT,
    updated_by      TEXT REFERENCES users(id),
    updated_at      TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE UNIQUE INDEX pricing_rules_key ON pricing_rules (coalesce(product, '*'), coalesce(action::text, '*')) WHERE active;

-- Computed price book in each sale currency (recomputed by the pricing job).
CREATE TABLE price_book (
    product         TEXT NOT NULL,
    action          price_action NOT NULL,
    years           SMALLINT NOT NULL,
    currency        CHAR(3) NOT NULL,
    customer_price_minor BIGINT NOT NULL,
    -- Breakdown for staff: cost converted, fees, expected payment fee, net margin.
    breakdown       JSONB NOT NULL,
    computed_at     TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (product, action, years, currency)
);

CREATE TABLE fx_rates (
    base            CHAR(3) NOT NULL,
    quote           CHAR(3) NOT NULL,
    rate            NUMERIC(18,8) NOT NULL CHECK (rate > 0),
    source          TEXT NOT NULL,
    fetched_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (base, quote)
);
```

```sql
-- DNS zones, records, history, templates.

CREATE TYPE dns_record_type AS ENUM ('A', 'AAAA', 'CNAME', 'MX', 'TXT', 'SRV', 'CAA', 'NS', 'ALIAS');
CREATE TYPE dns_sync_status AS ENUM ('pending', 'synced', 'error', 'suspended');

CREATE TABLE dns_zones (
    id              UUID PRIMARY KEY DEFAULT uuidv7(),
    workspace_id    UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    -- Zones exist for domains bought here and for external domains whose
    -- nameservers the customer points at Lokkstep.
    domain_id       UUID REFERENCES domains(id) ON DELETE SET NULL,
    name_ascii      TEXT NOT NULL,
    provider        TEXT NOT NULL,
    provider_zone_id TEXT,
    nameservers     TEXT[] NOT NULL DEFAULT '{}',   -- assigned by the DNS provider
    -- External zones: verified when the delegation points at our nameservers.
    delegation_verified_at TIMESTAMPTZ,
    dnssec_enabled  BOOLEAN NOT NULL DEFAULT false,
    serial          BIGINT NOT NULL DEFAULT 1,       -- bumped on each change set
    sync_status     dns_sync_status NOT NULL DEFAULT 'pending',
    sync_error      TEXT,
    synced_serial   BIGINT NOT NULL DEFAULT 0,
    last_drift_check_at TIMESTAMPTZ,
    created_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    deleted_at      TIMESTAMPTZ,
    version         INTEGER NOT NULL DEFAULT 1,
    UNIQUE (workspace_id, id)
);
CREATE UNIQUE INDEX dns_zones_name_live ON dns_zones (name_ascii) WHERE deleted_at IS NULL;
CREATE INDEX dns_zones_sync ON dns_zones (sync_status) WHERE sync_status IN ('pending', 'error');

CREATE TABLE dns_records (
    id          UUID PRIMARY KEY DEFAULT uuidv7(),
    workspace_id UUID NOT NULL,
    zone_id     UUID NOT NULL,
    -- Relative owner name: '@' for the apex, 'www', '_dmarc', '*.dev'.
    name        TEXT NOT NULL CHECK (name ~ '^(@|\*|(\*\.)?[a-z0-9_]([a-z0-9_-]{0,61}[a-z0-9_])?(\.[a-z0-9_]([a-z0-9_-]{0,61}[a-z0-9_])?)*)$'),
    type        dns_record_type NOT NULL,
    ttl         INTEGER NOT NULL DEFAULT 3600 CHECK (ttl BETWEEN 60 AND 86400),
    -- Type-specific data: {"address"}, {"target"}, {"priority","target"},
    -- {"text"}, {"priority","weight","port","target"}, {"flags","tag","value"}.
    data        JSONB NOT NULL,
    -- Which template or system feature manages it ('mail', 'tls', 'template:<key>'), NULL = user.
    managed_by  TEXT,
    comment     TEXT CHECK (char_length(comment) <= 200),
    created_by  TEXT REFERENCES users(id) ON DELETE SET NULL,
    created_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
    FOREIGN KEY (workspace_id, zone_id) REFERENCES dns_zones (workspace_id, id) ON DELETE CASCADE
);
CREATE INDEX dns_records_zone ON dns_records (zone_id, name, type);

-- Every change set (one save in the editor, one template apply, one system change).
CREATE TABLE dns_change_sets (
    id          UUID PRIMARY KEY DEFAULT uuidv7(),
    workspace_id UUID NOT NULL,
    zone_id     UUID NOT NULL,
    serial      BIGINT NOT NULL,
    -- [{op: add|update|delete, before, after}]
    changes     JSONB NOT NULL,
    source      TEXT NOT NULL,              -- 'editor' | 'template:<key>' | 'mail' | 'tls' | 'import' | 'undo' | 'staff' | 'api'
    actor_user_id TEXT,
    -- Set when a later change set undid this one.
    undone_by   UUID REFERENCES dns_change_sets(id),
    created_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (zone_id, serial),
    FOREIGN KEY (workspace_id, zone_id) REFERENCES dns_zones (workspace_id, id) ON DELETE CASCADE
);

-- Workspace templates (built-in templates live in code).
CREATE TABLE dns_templates (
    id          UUID PRIMARY KEY DEFAULT uuidv7(),
    workspace_id UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    key         TEXT NOT NULL CHECK (key ~ '^[a-z][a-z0-9_-]{1,47}$'),
    name        TEXT NOT NULL,
    description TEXT NOT NULL DEFAULT '',
    -- Variables ({name, label, type, default}) and records with {{var}} placeholders.
    variables   JSONB NOT NULL DEFAULT '[]'::jsonb,
    records     JSONB NOT NULL,
    created_by  TEXT REFERENCES users(id) ON DELETE SET NULL,
    created_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (workspace_id, key)
);
```

```sql
-- Email: mail domains, mailboxes, aliases, DNS verification.

CREATE TYPE mail_domain_status AS ENUM ('pending_dns', 'active', 'suspended', 'deleting');
CREATE TABLE mail_domains (
    id              UUID PRIMARY KEY DEFAULT uuidv7(),
    workspace_id    UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    name_ascii      TEXT NOT NULL,
    domain_id       UUID REFERENCES domains(id) ON DELETE SET NULL,
    zone_id         UUID REFERENCES dns_zones(id) ON DELETE SET NULL,
    provider        TEXT NOT NULL,
    provider_domain_id TEXT,
    status          mail_domain_status NOT NULL DEFAULT 'pending_dns',
    dkim_selector   TEXT,
    dkim_record     TEXT,                    -- public key record value from the provider
    -- Verification results of the last check (section 11).
    mx_ok           BOOLEAN NOT NULL DEFAULT false,
    spf_ok          BOOLEAN NOT NULL DEFAULT false,
    dkim_ok         BOOLEAN NOT NULL DEFAULT false,
    dmarc_ok        BOOLEAN NOT NULL DEFAULT false,
    dmarc_policy    TEXT,                    -- 'none' | 'quarantine' | 'reject' as published
    last_checked_at TIMESTAMPTZ,
    catch_all_mailbox_id UUID,
    created_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    deleted_at      TIMESTAMPTZ,
    UNIQUE (workspace_id, id)
);
CREATE UNIQUE INDEX mail_domains_name_live ON mail_domains (name_ascii) WHERE deleted_at IS NULL;

CREATE TABLE mailboxes (
    id              UUID PRIMARY KEY DEFAULT uuidv7(),
    workspace_id    UUID NOT NULL,
    mail_domain_id  UUID NOT NULL,
    local_part      TEXT NOT NULL CHECK (local_part ~ '^[a-z0-9]([a-z0-9._+-]{0,62}[a-z0-9])?$'),
    display_name    TEXT NOT NULL DEFAULT '',
    -- Lokkstep member this mailbox belongs to (NULL = shared mailbox).
    owner_user_id   TEXT REFERENCES users(id) ON DELETE SET NULL,
    quota_mb        INTEGER NOT NULL,
    used_mb         INTEGER,
    provider_mailbox_id TEXT,
    status          TEXT NOT NULL DEFAULT 'active' CHECK (status IN ('provisioning', 'active', 'suspended', 'deleting')),
    -- SMTP submission app password for Lokkstep sending features (agents,
    -- automations), encrypted; created only when the owner enables "Send from Lokkstep".
    app_password_wrapped_dek BYTEA,
    app_password_ciphertext  BYTEA,
    app_password_kek_id      TEXT,
    created_by      TEXT REFERENCES users(id) ON DELETE SET NULL,
    created_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    deleted_at      TIMESTAMPTZ,
    UNIQUE (workspace_id, id),
    FOREIGN KEY (workspace_id, mail_domain_id) REFERENCES mail_domains (workspace_id, id) ON DELETE CASCADE
);
CREATE UNIQUE INDEX mailboxes_address_live ON mailboxes (mail_domain_id, local_part) WHERE deleted_at IS NULL;

-- Who may use a mailbox from Lokkstep features (send as, read in a future mail module).
CREATE TABLE mailbox_access (
    workspace_id UUID NOT NULL,
    mailbox_id  UUID NOT NULL,
    user_id     TEXT NOT NULL,
    role        TEXT NOT NULL CHECK (role IN ('owner', 'delegate')),
    PRIMARY KEY (mailbox_id, user_id),
    FOREIGN KEY (workspace_id, mailbox_id) REFERENCES mailboxes (workspace_id, id) ON DELETE CASCADE,
    FOREIGN KEY (workspace_id, user_id) REFERENCES workspace_members (workspace_id, user_id) ON DELETE CASCADE
);

-- Aliases and forwards: an address that delivers to mailboxes and/or external addresses.
CREATE TABLE mail_aliases (
    id              UUID PRIMARY KEY DEFAULT uuidv7(),
    workspace_id    UUID NOT NULL,
    mail_domain_id  UUID NOT NULL,
    local_part      TEXT NOT NULL CHECK (local_part ~ '^[a-z0-9]([a-z0-9._+-]{0,62}[a-z0-9])?$'),
    mailbox_ids     UUID[] NOT NULL DEFAULT '{}',
    -- External forward targets; each must be confirmed by its recipient (anti-abuse).
    external_targets TEXT[] NOT NULL DEFAULT '{}',
    provider_alias_id TEXT,
    created_by      TEXT REFERENCES users(id) ON DELETE SET NULL,
    created_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    deleted_at      TIMESTAMPTZ,
    FOREIGN KEY (workspace_id, mail_domain_id) REFERENCES mail_domains (workspace_id, id) ON DELETE CASCADE,
    CHECK (cardinality(mailbox_ids) + cardinality(external_targets) BETWEEN 1 AND 50)
);
CREATE UNIQUE INDEX mail_aliases_address_live ON mail_aliases (mail_domain_id, local_part) WHERE deleted_at IS NULL;

CREATE TABLE mail_forward_confirmations (
    alias_id     UUID NOT NULL REFERENCES mail_aliases(id) ON DELETE CASCADE,
    target       TEXT NOT NULL,
    token_sha256 BYTEA NOT NULL UNIQUE,
    confirmed_at TIMESTAMPTZ,
    expires_at   TIMESTAMPTZ NOT NULL,
    PRIMARY KEY (alias_id, target)
);
```

```sql
-- TLS for custom hostnames that point at Lokkstep services.

CREATE TYPE custom_hostname_status AS ENUM ('pending_dns', 'issuing', 'active', 'renewing', 'error', 'removed');
CREATE TABLE custom_hostnames (
    id              UUID PRIMARY KEY DEFAULT uuidv7(),
    workspace_id    UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    hostname        TEXT NOT NULL,           -- ASCII, e.g. docs.acme.com
    -- 'docs_public' | 'forms' | 'agent_widget' | 'hosting' (later)
    target_service  TEXT NOT NULL,
    zone_id         UUID REFERENCES dns_zones(id) ON DELETE SET NULL,
    -- 'dns-01' when the zone is hosted here, else 'http-01'.
    challenge_type  TEXT NOT NULL CHECK (challenge_type IN ('dns-01', 'http-01')),
    status          custom_hostname_status NOT NULL DEFAULT 'pending_dns',
    status_reason   TEXT,
    cert_not_after  TIMESTAMPTZ,
    cert_storage_key TEXT,                   -- fullchain + encrypted key in object storage
    key_wrapped_dek BYTEA,
    key_kek_id      TEXT,
    acme_order_url  TEXT,
    last_attempt_at TIMESTAMPTZ,
    attempts        SMALLINT NOT NULL DEFAULT 0,
    created_by      TEXT REFERENCES users(id) ON DELETE SET NULL,
    created_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at      TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE UNIQUE INDEX custom_hostnames_live ON custom_hostnames (hostname) WHERE status <> 'removed';
CREATE INDEX custom_hostnames_renewal ON custom_hostnames (cert_not_after) WHERE status = 'active';
```

```sql
-- Abuse reports.

CREATE TYPE abuse_status AS ENUM ('new', 'triaged', 'action_taken', 'no_action', 'forwarded', 'closed');
CREATE TABLE cloud_abuse_reports (
    id              UUID PRIMARY KEY DEFAULT uuidv7(),
    -- 'phishing' | 'malware' | 'spam' | 'fraud' | 'csam' | 'trademark' | 'other'
    category        TEXT NOT NULL,
    target          TEXT NOT NULL,           -- domain, URL, email address or IP
    domain_id       UUID REFERENCES domains(id) ON DELETE SET NULL,
    workspace_id    UUID REFERENCES workspaces(id) ON DELETE SET NULL,
    reporter_email  TEXT,
    reporter_is_law_enforcement BOOLEAN NOT NULL DEFAULT false,
    description     TEXT NOT NULL CHECK (char_length(description) <= 10000),
    evidence_storage_keys TEXT[] NOT NULL DEFAULT '{}',
    status          abuse_status NOT NULL DEFAULT 'new',
    priority        SMALLINT NOT NULL DEFAULT 3 CHECK (priority BETWEEN 1 AND 4),
    -- Review target (e.g. 24 h for law-enforcement reports; configuration).
    review_due_at   TIMESTAMPTZ NOT NULL,
    assigned_to     TEXT REFERENCES users(id),
    actions         JSONB NOT NULL DEFAULT '[]'::jsonb,   -- [{at, by, action, note}]
    ip_hash         BYTEA,
    created_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    closed_at       TIMESTAMPTZ
);
CREATE INDEX cloud_abuse_queue ON cloud_abuse_reports (status, priority, review_due_at)
    WHERE status IN ('new', 'triaged');
```

```sql
-- One cloud account per customer workspace (AWS), for later hosting.

CREATE TYPE cloud_account_status AS ENUM ('requested', 'creating', 'baselining', 'active', 'suspended', 'closing', 'closed', 'failed');
CREATE TABLE cloud_customer_accounts (
    id              UUID PRIMARY KEY DEFAULT uuidv7(),
    workspace_id    UUID NOT NULL REFERENCES workspaces(id) ON DELETE RESTRICT,
    provider        TEXT NOT NULL DEFAULT 'aws',
    status          cloud_account_status NOT NULL DEFAULT 'requested',
    status_reason   TEXT,
    external_account_id TEXT,                -- AWS account id
    -- Root email alias on a Lokkstep-controlled ops domain (never the customer's).
    root_email      TEXT NOT NULL,
    organizational_unit TEXT,
    create_request_id TEXT,                  -- provider async request id
    -- Guardrail baseline version applied (SCPs, budgets, logging).
    baseline_version INTEGER,
    monthly_budget_usd NUMERIC(12,2),
    created_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    closed_at       TIMESTAMPTZ
);
CREATE UNIQUE INDEX cloud_customer_accounts_live ON cloud_customer_accounts (workspace_id, provider)
    WHERE status NOT IN ('closed', 'failed');
```

## 6. Permissions

Workspace permissions, declared in `services/api/src/cloud/permissions.rs`:

| Permission | Scopes | Flags | Meaning |
| --- | --- | --- | --- |
| `cloud:view` | workspace | | See domains, zones, mail domains, orders (no contact PII) |
| `domain:search` | workspace | | Search availability and prices |
| `domain:purchase` | workspace | sensitive | Register, renew, transfer in, restore (spends money) |
| `domain:manage` | workspace, resource(domain) | | Contacts, privacy, auto-renew, nameservers, transfer lock |
| `domain:view_contacts` | workspace, resource(domain) | sensitive | Read decrypted registrant data |
| `domain:transfer_out` | workspace, resource(domain) | sensitive | Unlock and reveal the auth code |
| `dns:view` | workspace, resource(dns_zone) | | Read zones and records |
| `dns:edit` | workspace, resource(dns_zone) | | Change records, apply templates, import, undo |
| `dns:manage_templates` | workspace | | Create and edit workspace DNS templates |
| `mail:view` | workspace | | See mail domains, mailboxes, aliases (no content) |
| `mail:manage` | workspace | sensitive | Create and delete mailboxes and aliases, reset passwords, quotas |
| `mail:send` | resource(mailbox) | | Send from a mailbox through Lokkstep features (granted by `mailbox_access`) |
| `hostname:manage` | workspace | | Connect custom hostnames to Lokkstep services |
| `cloud_account:manage` | workspace | sensitive | Request, view and close the workspace's cloud account |
| `cloud:billing` | workspace | sensitive | See cloud invoices and orders with prices |

System role mapping:

| Permission | owner | admin | member |
| --- | --- | --- | --- |
| cloud:view, domain:search, dns:view, mail:view | yes | yes | yes |
| domain:manage, dns:edit, dns:manage_templates, hostname:manage | yes | yes | |
| domain:purchase, domain:view_contacts, mail:manage, cloud:billing | yes | yes | |
| domain:transfer_out, cloud_account:manage | yes | | |

Implicit roles: `mailbox_access.role = owner | delegate` grants `mail:send`
on that mailbox.

Platform permissions (`PlatformAuthorizer` over `platform_staff.roles`):
`platform:cloud_ops` (orders, retries, balance, TLD switches, provider
sync, suspensions), `platform:pricing` (rules, previews), `platform:abuse`
(abuse queue and actions), `platform:support_read` (read customer cloud
state without PII). Staff never get workspace content permissions through
this.

## 7. GraphQL schema additions

```graphql
enum DomainStatus { PENDING_PAYMENT REGISTERING TRANSFER_PENDING ACTIVE EXPIRED REDEMPTION TRANSFERRED_OUT DELETED FAILED SUSPENDED }
enum RegistrantVerificationStatus { NOT_REQUIRED PENDING VERIFIED SUSPENDED }
enum CloudOrderKind { REGISTER RENEW TRANSFER_IN RESTORE MAILBOX_SUBSCRIPTION PRIVACY }
enum CloudOrderStatus { QUOTED AWAITING_PAYMENT PAID AWAITING_FUNDS PROVISIONING COMPLETED FAILED REFUND_PENDING REFUNDED CANCELED EXPIRED }
enum DnsRecordType { A AAAA CNAME MX TXT SRV CAA NS ALIAS }
enum DnsSyncStatus { PENDING SYNCED ERROR SUSPENDED }
enum MailDomainStatus { PENDING_DNS ACTIVE SUSPENDED DELETING }
enum CustomHostnameStatus { PENDING_DNS ISSUING ACTIVE RENEWING ERROR REMOVED }
enum CloudAccountStatus { REQUESTED CREATING BASELINING ACTIVE SUSPENDED CLOSING CLOSED FAILED }

type Money { amountMinor: Int!  currency: String!  "Formatted for the viewer's locale." formatted: String! }

type DomainAvailability {
  nameAscii: String!
  nameUnicode: String!
  tld: String!
  available: Boolean!
  premium: Boolean!
  "Reason when not purchasable: TAKEN, RESERVED, TLD_UNSUPPORTED, REQUIREMENTS."
  unavailableReason: String
  registerPrice: Money                     # 1 year, tax excluded
  renewPrice: Money
  transferPrice: Money
  requirements: JSON                       # TLD-specific requirements
  homographWarning: Boolean!
}

type DomainQuote {
  id: ID!                                  # quote token (signed), valid 15 minutes
  kind: CloudOrderKind!
  nameAscii: String!
  years: Int!
  price: Money!
  "Lines shown to the customer: registration, privacy (free or not), taxes estimated at checkout."
  lines: [QuoteLine!]!
  renewalPrice: Money
  expiresAt: DateTime!
}
type QuoteLine { label: String!  amount: Money! }

type Domain {
  id: ID!
  nameAscii: String!
  nameUnicode: String!
  tld: String!
  status: DomainStatus!
  statusReason: String
  registeredAt: DateTime
  expiresAt: DateTime
  autoRenew: Boolean!
  renewalPrice: Money
  privacyEnabled: Boolean!
  privacyAllowed: Boolean!
  transferLock: Boolean!
  policyLockUntil: DateTime
  registrantVerification: RegistrantVerificationStatus!
  registrantVerificationDeadline: DateTime
  registrant: DomainContact                # domain:view_contacts; summary otherwise
  adminContact: DomainContact
  techContact: DomainContact
  dnsMode: String!                         # "lokkstep" | "custom"
  nameservers: [String!]!
  zone: DnsZone
  mailDomain: MailDomain
  suspensions: DomainSuspensions!
  isPremium: Boolean!
  activity(first: Int, after: String): DomainActivityConnection!
  viewerPermissions: [String!]!
  version: Int!
}
type DomainSuspensions { dns: Boolean!  mail: Boolean!  registryHold: Boolean!  reason: String }
type DomainActivity { kind: String!  actor: User  actorIsStaff: Boolean!  details: JSON!  createdAt: DateTime! }

type DomainContact {
  id: ID!
  label: String!
  isOrganization: Boolean!
  countryCode: String!
  "Decrypted fields; null without domain:view_contacts."
  details: ContactDetails
  emailVerified: Boolean!
}
type ContactDetails { firstName: String!  lastName: String!  organization: String  email: String!  phone: String!  address1: String!  address2: String  city: String!  state: String  postalCode: String!  extra: JSON }

type CloudOrder {
  id: ID!
  kind: CloudOrderKind!
  status: CloudOrderStatus!
  statusReason: String
  domainName: String
  years: Int
  price: Money!
  "Hosted payment page while AWAITING_PAYMENT."
  checkoutUrl: String
  createdBy: User
  createdAt: DateTime!
  completedAt: DateTime
}

type DnsZone {
  id: ID!
  nameAscii: String!
  nameUnicode: String!
  domain: Domain
  nameservers: [String!]!
  delegationVerified: Boolean!
  dnssecEnabled: Boolean!
  serial: Int!
  syncStatus: DnsSyncStatus!
  syncError: String
  records(type: DnsRecordType, search: String): [DnsRecord!]!
  history(first: Int, after: String): DnsChangeSetConnection!
  viewerPermissions: [String!]!
  version: Int!
}
type DnsRecord { id: ID!  name: String!  fqdn: String!  type: DnsRecordType!  ttl: Int!  data: JSON!  managedBy: String  comment: String  updatedAt: DateTime! }
type DnsChangeSet { id: ID!  serial: Int!  changes: JSON!  source: String!  actor: User  undone: Boolean!  createdAt: DateTime! }
type DnsTemplate { key: ID!  name: String!  description: String!  builtIn: Boolean!  variables: JSON!  records: JSON! }
type DnsTemplatePreview { adds: [DnsRecord!]!  updates: [DnsRecordChange!]!  conflicts: [DnsConflict!]! }
type DnsRecordChange { before: DnsRecord!  after: DnsRecord! }
type DnsConflict { record: DnsRecord!  reason: String! }

type MailDomain {
  id: ID!
  nameAscii: String!
  status: MailDomainStatus!
  checks: MailDnsChecks!
  "Records to publish when the zone is not hosted here."
  requiredRecords: [RequiredDnsRecord!]!
  mailboxes: [Mailbox!]!
  aliases: [MailAlias!]!
  catchAll: Mailbox
  clientSettings: MailClientSettings!
}
type MailDnsChecks { mx: Boolean!  spf: Boolean!  dkim: Boolean!  dmarc: Boolean!  dmarcPolicy: String  lastCheckedAt: DateTime  problems: [String!]! }
type RequiredDnsRecord { name: String!  type: DnsRecordType!  value: String!  priority: Int  present: Boolean! }
type MailClientSettings { imapHost: String!  imapPort: Int!  smtpHost: String!  smtpPort: Int!  webmailUrl: String }
type Mailbox { id: ID!  address: String!  displayName: String!  owner: User  quotaMb: Int!  usedMb: Int  status: String!  sendFromLokkstep: Boolean!  access: [MailboxAccess!]!  createdAt: DateTime! }
type MailboxAccess { user: User!  role: String! }
type MailAlias { id: ID!  address: String!  mailboxes: [Mailbox!]!  externalTargets: [ExternalForwardTarget!]!  createdAt: DateTime! }
type ExternalForwardTarget { address: String!  confirmed: Boolean! }
"Returned once when a mailbox is created or its password reset, if the provider requires us to set one."
type MailboxWithPassword { mailbox: Mailbox!  temporaryPassword: String }

type CustomHostname { id: ID!  hostname: String!  targetService: String!  status: CustomHostnameStatus!  statusReason: String  requiredRecord: RequiredDnsRecord  certNotAfter: DateTime }

type CloudCustomerAccount { id: ID!  provider: String!  status: CloudAccountStatus!  statusReason: String  externalAccountId: String  monthlyBudgetUsd: Float  createdAt: DateTime! }

input DomainSearchInput { workspaceId: ID!  query: String!  tlds: [String!]  "Also return suggestions (name variations)." suggestions: Boolean = true }
input DomainQuoteInput { workspaceId: ID!  kind: CloudOrderKind!  nameAscii: String!  years: Int = 1  domainId: ID }
input ContactInput {
  label: String!
  isOrganization: Boolean!
  firstName: String!  lastName: String!  organization: String
  email: String!  phone: String!
  address1: String!  address2: String  city: String!  state: String  postalCode: String!  countryCode: String!
  extra: JSON
}
input CreateDomainOrderInput {
  quoteId: ID!
  registrantContactId: ID
  newRegistrant: ContactInput
  "Admin/tech default to the registrant."
  adminContactId: ID
  techContactId: ID
  privacy: Boolean = true
  autoRenew: Boolean = true
  "TRANSFER_IN only."
  authCode: String
  "Accept the registration agreement and registrant notices (required, versioned)."
  acceptedAgreementVersion: String!
  "Where to return after the hosted payment page."
  returnTo: String!
}
input DnsRecordInput { name: String!  type: DnsRecordType!  ttl: Int = 3600  data: JSON!  comment: String }
input DnsChangeInput {
  zoneId: ID!
  expectedSerial: Int!
  add: [DnsRecordInput!]
  update: [DnsRecordUpdateInput!]
  delete: [ID!]
}
input DnsRecordUpdateInput { id: ID!  record: DnsRecordInput! }
input CreateMailboxInput { mailDomainId: ID!  localPart: String!  displayName: String  ownerUserId: ID  quotaMb: Int }

extend type Query {
  searchDomains(input: DomainSearchInput!): [DomainAvailability!]!            # domain:search; rate limited
  quoteDomain(input: DomainQuoteInput!): DomainQuote!                         # domain:search
  domains(workspaceId: ID!, search: String, status: [DomainStatus!], first: Int, after: String): DomainConnection!   # cloud:view
  domain(id: ID!): Domain
  domainContacts(workspaceId: ID!): [DomainContact!]!                         # domain:manage (details need view_contacts)
  cloudOrders(workspaceId: ID!, first: Int, after: String): CloudOrderConnection!   # cloud:billing
  dnsZone(id: ID!): DnsZone                                                   # dns:view
  dnsZones(workspaceId: ID!): [DnsZone!]!
  dnsTemplates(workspaceId: ID!): [DnsTemplate!]!
  previewDnsTemplate(zoneId: ID!, templateKey: String!, variables: JSON): DnsTemplatePreview!
  exportDnsZone(zoneId: ID!): String!                                         # zone file text
  mailDomains(workspaceId: ID!): [MailDomain!]!                               # mail:view
  mailboxPrice(workspaceId: ID!, quotaMb: Int!): Money!
  customHostnames(workspaceId: ID!): [CustomHostname!]!
  cloudCustomerAccount(workspaceId: ID!): CloudCustomerAccount                # cloud_account:manage
}

extend type Mutation {
  "Creates the order and returns it with the hosted payment URL."
  createDomainOrder(input: CreateDomainOrderInput!): CloudOrder!              # domain:purchase
  renewDomain(domainId: ID!, years: Int!, returnTo: String!): CloudOrder!     # domain:purchase
  restoreDomain(domainId: ID!, returnTo: String!): CloudOrder!                # domain:purchase
  cancelCloudOrder(orderId: ID!): CloudOrder!                                 # before payment only

  createDomainContact(workspaceId: ID!, input: ContactInput!): DomainContact! # domain:manage
  updateDomainContact(contactId: ID!, input: ContactInput!): DomainContact!   # domain:manage; registrant change rules (section 10)
  setDomainContacts(domainId: ID!, registrantContactId: ID, adminContactId: ID, techContactId: ID): Domain!
  setDomainPrivacy(domainId: ID!, enabled: Boolean!): Domain!                 # domain:manage
  setDomainAutoRenew(domainId: ID!, enabled: Boolean!): Domain!               # domain:manage
  setDomainTransferLock(domainId: ID!, locked: Boolean!): Domain!             # locked=false needs domain:transfer_out
  "Reveals the auth code once per request; audited; also emailed to the registrant."
  requestDomainAuthCode(domainId: ID!): String!                               # domain:transfer_out
  setDomainNameservers(domainId: ID!, mode: String!, nameservers: [String!]): Domain!   # domain:manage
  resendRegistrantVerification(domainId: ID!): Domain!                        # domain:manage
  "Moves a domain (with its zone and mail) to another workspace the viewer owns, same billing owner."
  moveDomainToWorkspace(domainId: ID!, targetWorkspaceId: ID!): Domain!       # owner of both workspaces

  createDnsZone(workspaceId: ID!, nameAscii: String!): DnsZone!               # dns:edit (external domains)
  "Atomic change set; fails with DNS_SERIAL_CONFLICT when expectedSerial is stale."
  changeDnsRecords(input: DnsChangeInput!): DnsZone!                          # dns:edit
  applyDnsTemplate(zoneId: ID!, templateKey: String!, variables: JSON, replaceConflicts: Boolean = false): DnsZone!
  importDnsZone(zoneId: ID!, zoneFile: String!, replaceAll: Boolean = false): DnsZone!
  undoDnsChangeSet(changeSetId: ID!): DnsZone!                                # dns:edit
  verifyDnsDelegation(zoneId: ID!): DnsZone!
  saveDnsTemplate(workspaceId: ID!, key: String!, name: String!, description: String, variables: JSON, records: JSON!): DnsTemplate!
  deleteDnsTemplate(workspaceId: ID!, key: String!): ID!

  enableMail(domainNameAscii: String!, workspaceId: ID!): MailDomain!         # mail:manage
  checkMailDns(mailDomainId: ID!): MailDomain!                                # mail:view
  setDmarcPolicy(mailDomainId: ID!, policy: String!, reportEmail: String): MailDomain!   # mail:manage + dns:edit
  createMailbox(input: CreateMailboxInput!): MailboxWithPassword!             # mail:manage; adds to the mailbox subscription
  updateMailbox(mailboxId: ID!, displayName: String, quotaMb: Int, ownerUserId: ID): Mailbox!
  resetMailboxPassword(mailboxId: ID!): MailboxWithPassword!                  # mail:manage, or the mailbox owner
  setMailboxSendFromLokkstep(mailboxId: ID!, enabled: Boolean!): Mailbox!     # mailbox owner
  setMailboxAccess(mailboxId: ID!, userId: ID!, role: String): Mailbox!       # mail:manage
  deleteMailbox(mailboxId: ID!): ID!                                          # mail:manage
  createMailAlias(mailDomainId: ID!, localPart: String!, mailboxIds: [ID!], externalTargets: [String!]): MailAlias!
  updateMailAlias(aliasId: ID!, mailboxIds: [ID!], externalTargets: [String!]): MailAlias!
  deleteMailAlias(aliasId: ID!): ID!
  setCatchAll(mailDomainId: ID!, mailboxId: ID): MailDomain!

  connectCustomHostname(workspaceId: ID!, hostname: String!, targetService: String!): CustomHostname!   # hostname:manage
  removeCustomHostname(id: ID!): ID!

  requestCloudCustomerAccount(workspaceId: ID!, monthlyBudgetUsd: Float!): CloudCustomerAccount!      # cloud_account:manage
  closeCloudCustomerAccount(workspaceId: ID!): CloudCustomerAccount!
}

type CloudEvent { kind: String!  domain: Domain  order: CloudOrder  zone: DnsZone  mailDomain: MailDomain  hostname: CustomHostname  occurredAt: DateTime! }
extend type Subscription {
  "Order progress, sync status, verification checks for the workspace's cloud resources."
  cloudEvents(workspaceId: ID!): CloudEvent!                                  # cloud:view
}
```

Staff operations are a separate GraphQL root field group `staff { ... }`
(same schema, guarded by `PlatformAuthorizer`, hidden from codegen for the
customer app through a separate document set): `resellerAccounts`,
`recordResellerTopUp`, `syncResellerBalance`, `pricingRules`,
`upsertPricingRule`, `pricePreview(product, action, years, currency)`
(returns the full breakdown with "customer pays / Lokkstep keeps"),
`syncProviderCosts`, `setTldEnabled`, `cloudOrdersQueue`, `retryCloudOrder`,
`refundCloudOrder`, `abuseReports`, `abuseAction`, `suspendDomainService`.

Public REST endpoints (no session): `POST /abuse/reports` (form and JSON,
rate limited, attachments through presigned uploads), `GET
/mail/forward/confirm/{token}`, ACME `GET /.well-known/acme-challenge/{token}`
for HTTP-01 on custom hostnames.

### 7.1 Error codes

| Code | When |
| --- | --- |
| `DOMAIN_INVALID` | syntax, length, IDN rules, or homograph mixing refused by the TLD |
| `TLD_UNSUPPORTED` | TLD not enabled |
| `DOMAIN_UNAVAILABLE` | taken or reserved at order time |
| `QUOTE_EXPIRED` | quote older than 15 minutes, or the provider price changed (a new quote is returned in `extensions.quote`) |
| `PREMIUM_PRICE_CHANGED` | premium price differs from the quote |
| `TLD_REQUIREMENTS_UNMET` | registrant does not meet TLD requirements; `extensions.requirements` |
| `CONTACT_INVALID` | contact fails validation (phone format, country, postal code) |
| `AGREEMENT_NOT_ACCEPTED` | `acceptedAgreementVersion` missing or not the current version |
| `AUTH_CODE_INVALID` | transfer auth code refused by the losing registrar (async: order failure reason) |
| `TRANSFER_LOCKED` | policy lock or registrar lock active, or domain too recent |
| `TRANSFER_NOT_ALLOWED` | domain status forbids transfer (expired, hold) |
| `RENEWAL_TOO_FAR` | renewal beyond the registry maximum (usually 10 years total) |
| `RESTORE_NOT_AVAILABLE` | not in redemption or TLD without restore |
| `PURCHASE_LIMIT` | fraud velocity limits (section 13) |
| `PURCHASE_REVIEW` | order held for manual review (not an error for the UI: order status shows it) |
| `DNS_RECORD_INVALID` | record data fails validation; `extensions.field` |
| `DNS_CNAME_CONFLICT` | CNAME with other records at the same name, or at the apex |
| `DNS_SERIAL_CONFLICT` | `expectedSerial` is stale |
| `DNS_MANAGED_RECORD` | editing a record managed by mail or TLS without `replaceConflicts` or detaching it |
| `DNS_TOO_MANY_RECORDS` | over 1,000 records per zone |
| `DNS_ZONE_EXISTS` | zone already hosted (in any workspace: `extensions.ownership = other` without details) |
| `DNS_IMPORT_INVALID` | zone file parse errors with line numbers |
| `DELEGATION_NOT_VERIFIED` | external zone used for mail or TLS before its nameservers point here |
| `MAILBOX_EXISTS`, `ALIAS_EXISTS` | address already used by a mailbox or alias |
| `MAIL_DNS_NOT_READY` | mailbox creation before MX and SPF verify (allowed with a warning on hosted zones; blocked for external until verified) |
| `FORWARD_NOT_CONFIRMED` | external forward target not confirmed yet (alias saved; target inactive) |
| `HOSTNAME_NOT_POINTED` | custom hostname record missing or wrong |
| `CLOUD_ACCOUNT_DISABLED` (Unavailable) | cloud accounts feature off |
| `PROVIDER_UNAVAILABLE` (Unavailable) | provider outage; orders already paid keep retrying |
| `REAUTH_REQUIRED` | sensitive action without a sign-in in the last 10 minutes (section 17) |
| `DOMAIN_MOVE_NOT_ALLOWED` | moving a domain to a workspace the viewer does not own, or with a different billing owner |
| `RATE_LIMITED` | search (30 per minute per user), quotes, abuse form |

## 8. Order flow

```
quoteDomain        -> live provider check (availability + price) -> DomainQuote
                      (signed token holding the frozen quote, 15 min)
createDomainOrder  -> verify token, fraud checks (13), contact validation,
                      TLD requirements, agreement acceptance recorded,
                      cloud_orders(status awaiting_payment), gateway creates a
                      hosted payment for the exact amount -> checkoutUrl
payment webhook    -> gateway marks the payment paid and calls the core
                      internal endpoint POST /internal/cloud/orders/{id}/paid
                      (service JWT) -> status paid, job enqueued
order worker       -> reserve reseller balance (row lock on reseller_accounts):
                        available = provider_balance - reserved
                        if available - cost < safety_buffer -> awaiting_funds,
                          alert staff, retry every 10 min (max 48 h, then refund)
                      provider call with provider_idempotency_key
                        success -> domain row (active / transfer_pending),
                                   capture ledger entry, status completed,
                                   DNS zone + default records (lokkstep mode),
                                   notices (registration agreement copy,
                                   registrant verification banner)
                        retryable error -> backoff (1, 5, 15, 60 min), max 24 h
                        final error -> release reservation, refund_pending ->
                                   gateway refund -> refunded, customer notified
```

- **Payments**: the gateway billing module gains `POST /internal/billing/cloud-payments`
  (create a hosted Checkout in payment mode for a server-computed amount
  and description, with Stripe Tax, metadata `cloud_order_id`, and
  `setup_future_usage` so auto-renew can charge off-session) and
  `POST /internal/billing/cloud-refunds`. Amounts never come from the
  client: the core sends the order's frozen price over the internal
  channel. Webhook handling stays idempotent (ADR 0008).
- **Mailbox subscription**: mailboxes are billed monthly as a Stripe
  subscription item with quantity = number of mailboxes per size tier; the
  unit prices are Stripe prices created by the gateway from the price book
  (lookup keys `lokkstep_cloud_mailbox_<tier>_<currency>_<book version>`),
  so a price change creates new prices and applies at the next period.
- **Auto-renew**: daily job picks domains with `auto_renew` and
  `expires_at` within `AUTO_RENEW_LEAD_DAYS` (default 30): creates a renew
  order, charges the saved payment method off-session through the gateway;
  failure -> notify owner and admins, retry after 3 and 7 days, then stop
  and send the expiry notices. The price charged is the current price book
  price; customers are notified of price changes at least
  `PRICE_CHANGE_NOTICE_DAYS` (default 30) before a renewal at a new price.
- **Transfers in**: order completes into `transfer_pending`; the sync job
  follows provider status until completed (domain `active`, expiry
  extended by one year as the registry applies) or failed (auto refund).
- **Refunds after registration**: not offered by default (registry costs are
  sunk); staff may refund manually within the registry's add grace period
  when the provider supports deletion with credit (Q9).

## 9. Pricing

Computation (`cloud/pricing.rs`, pure function with unit tests), per
product, action, years and sale currency:

```
cost        = provider_cost + pass_through_fees                (provider currency)
cost_sale   = cost * fx(provider_currency -> sale_currency) * (1 + FX_BUFFER_PCT)
margin      = max(cost_sale * rule.margin_pct, rule.min_margin)
pre_fees    = cost_sale + margin
price       = round(rule.rounding, (pre_fees + PAYMENT_FEE_FIXED) / (1 - PAYMENT_FEE_PCT))
expected_payment_fee = price * PAYMENT_FEE_PCT + PAYMENT_FEE_FIXED
net_margin  = price - expected_payment_fee - cost_sale
assert net_margin >= rule.min_margin   (else the pricing job raises the price
                                        to the next rounding step and logs)
```

- `PAYMENT_FEE_PCT`, `PAYMENT_FEE_FIXED` per currency, `FX_BUFFER_PCT`
  (default 2 %) are configuration read at startup and shown in the staff
  pricing page; their values must come from the current payment processor
  contract and are not set in this spec (Q8). Taxes are added at checkout
  by Stripe Tax and are not part of the price book.
- Multi-year prices are computed per year count from the provider's
  multi-year costs (not "price x years" unless the provider says so).
- Premium domains are never in the price book: their quote is computed
  live with the same formula from the provider's premium cost.
- **Refresh**: provider costs nightly and when the provider notifies price
  changes; FX hourly; price book recomputed after either; a price that
  changes by more than 10 % is held for staff confirmation
  (`price_book_pending`, CL3) before it goes live.
- **Staff preview table** (for every product/action/currency):

  | Field | Example meaning |
  | --- | --- |
  | Customer pays | price (tax excluded) |
  | Provider cost | converted cost incl. pass-through fees |
  | Payment fee (expected) | processor fee on the price |
  | FX buffer | amount reserved for conversion moves |
  | Lokkstep keeps | net margin after all of the above |

  The preview recomputes live while editing a rule, and the rule cannot be
  saved if any product it affects would have `net_margin < min_margin`.

## 10. ICANN reseller obligations

Implemented as product behaviour; all periods are configuration, confirmed
in CL1 against current ICANN policy and the registrar's reseller
agreement:

| Obligation | Implementation |
| --- | --- |
| Registration agreement and registrant notices | Checkout shows the registration agreement (versioned document from the registrar plus Lokkstep terms), the registrant benefits and responsibilities notice, and the registrar's identity; acceptance is stored with version, user, time and IP hash in `domain_events_log` (`agreement_accepted`). |
| Accurate registrant data | Contact validation (email format and MX check, phone E.164, postal format per country, required fields per TLD); contacts editable at any time; yearly data accuracy reminder email (`CONTACT_REMINDER_INTERVAL_DAYS`, default 365) if the registrar does not send it. |
| Registrant email verification | After registration, transfer or registrant email change, the registrar sends the verification email; the adapter reports `pending` with its deadline (`REGISTRANT_VERIFICATION_DAYS`, default 15); Lokkstep shows a banner, sends reminders on days 3, 7, 12 (`verification_reminder`), offers "Resend", and shows `suspended` if the deadline passes (registrar action). |
| Renewal reminders (expiration notices) | Emails to the registrant and workspace owner at `RENEWAL_NOTICE_DAYS` (default 30 and 7 before expiry) and `POST_EXPIRY_NOTICE_DAYS` (default 3 after), deduped by `domain_notices_sent`; content includes the renewal price and how to renew. |
| Transfer locks and auth codes | Registrar lock on by default; `policy_lock_until` after registration, transfer in and change of registrant (`TRANSFER_LOCK_DAYS`, default 60, with the change-of-registrant opt-out offered when policy allows); `requestDomainAuthCode` returns the code within the same request when the provider provides it immediately, and always within `AUTH_CODE_MAX_DAYS` (default 5); the code is also emailed to the registrant; every reveal is audited. |
| Change of registrant | Changing name, organization or email of the registrant is a "change of registrant": requires confirmation by email from the current registrant (and the new one when different), triggers the policy lock unless opted out; handled through the provider's flow when it exists. |
| Abuse contact | `abuse@<support domain>` and `/abuse` form published in the website footer and WHOIS/RDAP reseller fields where the registrar allows; reports handled per section 12. |
| Privacy and data protection | Privacy service on by default where `privacy_allowed`; contact PII encrypted at rest; access limited to `domain:view_contacts` and audited. |
| Record keeping | Orders, agreements, contact changes, notices sent and abuse actions kept for `CLOUD_RECORD_RETENTION_YEARS` (default 3 after the registration ends), exempt from the purge job. |
| Escrow and registrar data | The registrar handles data escrow; the adapter submits complete contact data so the registrar can comply. |

## 11. DNS, mail DNS automation and TLS

### 11.1 DNS editor rules

- Validation per type: A (IPv4, not private unless `allow_private` for
  split setups; warning only), AAAA, CNAME (target FQDN, not at apex, no
  other record at the same name), MX (priority 0 to 65535, target FQDN not
  an IP), TXT (UTF-8 to ASCII check, auto-split into 255-byte strings,
  total 4,000 bytes), SRV (`_service._proto` name), CAA (flags 0 or 128,
  tags `issue`, `issuewild`, `iodef`), NS (only below the apex: subdelegation),
  ALIAS (apex flattening, only if the DNS provider supports it).
- Change sets are atomic and serialised per zone with `expectedSerial`; each
  produces a `dns_change_sets` row and a sync job.
- **Undo** creates the inverse change set (if the records still match the
  "after" state; otherwise `DNS_SERIAL_CONFLICT` with the differing
  records).
- **Reconciler** (job, per zone, debounced 2 s): reads provider records,
  computes the diff with desired records, applies it, sets
  `synced_serial`; failure -> `error` with the provider message (sanitised)
  and retries with backoff. A daily drift check reports records changed at
  the provider outside Lokkstep (should not happen; staff alert).
- Suspension (`dns_suspended_at`): the reconciler replaces the zone content
  with a minimal parking set (SOA/NS only) without deleting desired
  records; lifting the suspension restores them.
- Zone file import/export: RFC 1035 master file format, `$ORIGIN` and
  `$TTL` supported, unsupported types reported per line.
- Built-in templates (code, `cloud/dns_templates/`): `lokkstep-mail` (MX,
  SPF, DKIM, DMARC from the mail provider config), `verification-txt`
  (any TXT token), `redirect-www` (later with hosting), and templates for
  common third-party email and site providers whose record values are
  copied from each provider's current documentation in CL4 (Q10 decides the
  list). Templates have variables and mark their records `managed_by =
  template:<key>` so they can be updated or removed as a unit.

### 11.2 Mail DNS automation

- `enableMail`: creates the mail domain at the provider, receives MX hosts,
  the SPF include and the DKIM selector and key, then:
  - hosted zone: applies `lokkstep-mail` records (`managed_by = mail`):
    MX, `@ TXT "v=spf1 include:<provider spf> ~all"` (merged into an
    existing SPF record instead of adding a second one; refuses with a
    clear problem if the merged record would exceed 10 DNS lookups), DKIM
    TXT or CNAME at `<selector>._domainkey`, and `_dmarc TXT
    "v=DMARC1; p=none; rua=mailto:<report address>"` when no DMARC record
    exists (`reportEmail` default: the workspace owner's mailbox on that
    domain if any, else none);
  - external zone: shows `requiredRecords` with a copy button and a check.
- Checker (`checkMailDns`, and a job every 30 minutes while
  `pending_dns`, daily when `active`): resolves MX, TXT, DKIM and DMARC
  with a Rust DNS resolver (candidate: `hickory-resolver`) against public
  resolvers, bypassing caches where possible; sets the `*_ok` flags and
  `problems` (two SPF records, missing include, DKIM mismatch, DMARC
  syntax). Mail domain becomes `active` when MX and SPF and DKIM are ok.
- DMARC progression: after 14 days `active` with all checks green, the UI
  suggests moving to `quarantine`, then `reject` (`setDmarcPolicy`), never
  automatically.

### 11.3 TLS for custom hostnames

- `connectCustomHostname(hostname, targetService)`: if the hostname's zone is
  hosted here, Lokkstep creates the CNAME to the service's edge hostname
  (`managed_by = tls`) and uses DNS-01; otherwise it shows the required
  CNAME and uses HTTP-01 once the CNAME resolves.
- ACME account per environment (key encrypted with the envelope helper);
  orders retried with backoff respecting the CA's rate limits (per
  registered domain and per account; values read from configuration, Q7).
- Certificates are stored in object storage (spec 03 `ObjectStore`) with
  the private key encrypted; the edge (reverse proxy) loads them through an
  internal endpoint `GET /internal/tls/{hostname}` (service JWT) with an
  in-memory cache; renewal starts 30 days before expiry, alerts at 14 days.
- Removing a hostname revokes nothing (lets the certificate expire),
  deletes the key, and removes managed records.

## 12. Abuse handling

- Intake: public form `/abuse` (category, target, description, evidence
  uploads, reporter email optional unless law enforcement), and the abuse
  mailbox piped into the same table by the inbound mail source (spec 04).
  Rate limits per IP hash; reporter gets an acknowledgment with the report
  id.
- Triage queue for `platform:abuse`: matches the target to Lokkstep
  domains, zones and mailboxes; priority 1 for CSAM and law-enforcement
  reports, 2 for phishing and malware, 3 for spam and fraud, 4 for others;
  `review_due_at` from priority (`ABUSE_REVIEW_HOURS_P1`, default 24).
- Actions (each audited, visible to the customer in domain activity unless
  legally restricted): request customer action (notice with deadline),
  suspend DNS, suspend mail, set registry hold through the registrar,
  forward to the registrar's abuse desk (for registrar-level matters and
  anything the registrar must decide), forward to the hosting provider
  when the content is hosted elsewhere, close with no action. CSAM reports
  follow a dedicated legal procedure (Q11) and never store the material
  beyond what the procedure requires.
- Customer notification and appeal: an email and an in-app banner on the
  domain; appeal through a reply form routed back to the report.
- Repeat offenders: three upheld reports in 90 days flag the workspace for
  purchase review (section 13).

## 13. Fraud and purchase controls

- First purchase requires: verified email of the buyer (FusionAuth
  `email_verified`), a workspace older than 1 hour, and a successful payment
  without a high risk outcome from the payment processor's fraud screening
  (the gateway passes the outcome to the order).
- Velocity limits (configuration): new workspaces (younger than 30 days)
  10 registrations per day and 30 per month; established workspaces 100
  per day; more needs staff approval.
- Name screening: domains containing protected-brand terms or typos of
  well-known brands from a staff-maintained list, or homograph mixes, go to
  `PURCHASE_REVIEW` (order paid, held up to 24 h; refunded if refused).
- Chargebacks on a cloud order: the domain gets the registrar lock, auto
  renew is turned off, the workspace is flagged; staff decide (Q9).

## 14. Per-customer cloud accounts (AWS)

- Feature flag `CLOUD_ACCOUNTS_ENABLED` (off by default). Requested by
  `requestCloudCustomerAccount` with a monthly budget.
- `CloudAccountProvider::create` (AWS Organizations, from the management
  account through an assumed role with only the needed permissions):
  creates the account in the `customers` organizational unit with a root
  email alias on a Lokkstep-controlled ops domain (`aws+<workspace
  short id>@<ops domain>`), polls the asynchronous creation status, then
  applies the **baseline** (versioned, idempotent): service control
  policies (deny leaving the organization, deny disabling audit logging,
  region allowlist, deny root user actions), an organization-wide audit
  trail, a budget with alerts at 50/80/100 % to Lokkstep ops and the
  workspace owner, and a cross-account role that only the Lokkstep hosting
  control plane can assume (external id per account).
- Status `active` means ready; no customer resources are created by this
  spec. The customer never receives root credentials.
- Closing: on request or workspace deletion, status `closing`, the account
  is suspended by policy, resources (later) are torn down, then closed
  through the provider API (subject to the provider's closure limits; a
  queue retries daily).
- Exact API names, quotas and closure rules are verified against current
  AWS documentation in CL10.

## 15. Domain events

| Event | Topic | Notes |
| --- | --- | --- |
| `cloud.order.created`, `cloud.order.paid`, `cloud.order.completed`, `cloud.order.failed`, `cloud.order.refunded` | `ws:{ws}` | amounts in payload for `cloud:billing` audiences only (subscription filter) |
| `cloud.domain.registered`, `cloud.domain.transferred_in`, `cloud.domain.renewed`, `cloud.domain.expired`, `cloud.domain.transferred_out`, `cloud.domain.deleted` | `ws:{ws}` | |
| `cloud.domain.settings_changed` | `ws:{ws}` | privacy, auto-renew, lock, nameservers |
| `cloud.domain.auth_code_revealed` | `ws:{ws}` | audited; actor in payload |
| `cloud.domain.verification_changed` | `ws:{ws}` | |
| `cloud.dns.changed` | `dns_zone:{id}` | change set id and serial |
| `cloud.dns.sync_failed`, `cloud.dns.synced` | `dns_zone:{id}` | |
| `cloud.mail.domain_enabled`, `cloud.mail.checks_changed`, `cloud.mail.mailbox_created`, `cloud.mail.mailbox_deleted`, `cloud.mail.alias_changed` | `ws:{ws}` | no passwords |
| `cloud.hostname.status_changed` | `ws:{ws}` | |
| `cloud.abuse.action_taken` | `ws:{ws}` | customer-visible subset |
| `cloud.account.status_changed` | `ws:{ws}` | |

Notifications: order completed/failed, renewal upcoming (also email),
renewal charge failed, domain expired, registrant verification pending,
DNS sync error, mail checks failing for 24 h, certificate renewal failing,
abuse notice, price change before renewal.

`module_audit_log` rows: contact views (decrypt), auth code reveals,
transfer lock changes, nameserver changes, mailbox creation/deletion and
password resets, staff actions, pricing rule changes, balance top-ups and
adjustments.

## 16. UI

### 16.1 Routes

| Route | Screen |
| --- | --- |
| `/w/:ws/cloud` | Cloud home: domains, mail, hostnames summary, alerts (verification, expiring, DNS errors) |
| `/w/:ws/cloud/domains/search` | Search: big input, results by TLD with prices, suggestions, cart (max 20 items) |
| `/w/:ws/cloud/checkout` | Contacts, privacy, auto-renew, years, agreement, total, pay |
| `/w/:ws/cloud/domains` | Domain list: name, status, expiry, auto-renew, privacy, DNS mode, mail status |
| `/w/:ws/cloud/domains/:id` | Domain tabs: Overview, DNS, Email, Hostnames, Settings (contacts, privacy, lock, transfer), Activity |
| `/w/:ws/cloud/domains/transfer` | Transfer in: domain, auth code, eligibility check, price |
| `/w/:ws/cloud/email` | Mail domains, mailboxes, aliases, client settings |
| `/w/:ws/cloud/orders` | Orders and receipts |
| `/w/:ws/settings/cloud-account` | AWS account request and status (flagged) |
| `/staff/cloud/*` | Staff: balance and ledger, orders queue, pricing rules with preview table, TLD catalog, abuse queue |
| `/abuse` | Public abuse report form (website and app) |

### 16.2 DNS editor

- Table grouped by name with type chips, TTL, value, managed badge
  (Mail, TLS, Template X) with tooltip; inline add row at the top; edits
  are staged locally (yellow highlight, red strike-through for deletes)
  and saved together as one change set with a diff summary dialog
  ("3 changes: 1 add, 1 update, 1 delete").
- Live validation messages under fields; CNAME conflicts shown before
  saving; propagation hint (TTL) after saving; sync status pill (Pending,
  Synced, Error with details).
- History drawer: change sets with author, source, diff, Undo button.
- Templates button: picker, variables form, preview of adds and conflicts.

### 16.3 Keyboard shortcuts

| Keys | Where | Action |
| --- | --- | --- |
| `G` then `D` | global | Go to domains |
| `/` | search, lists, DNS editor | Focus search or filter |
| `Enter` | search results | Add the focused domain to the cart |
| `Mod+Enter` | search, cart | Go to checkout |
| `N` | DNS editor | New record row |
| `E` or `Enter` | DNS editor | Edit the focused record |
| `Backspace` / `Delete` | DNS editor | Stage delete of the focused record |
| `Mod+S` | DNS editor | Review and save staged changes |
| `Esc` | DNS editor | Discard the current row edit; second `Esc` asks to discard all staged changes |
| `Mod+Z` | DNS editor | Unstage the last staged change (before save) |
| `H` | DNS editor | Toggle history drawer |
| `T` | DNS editor | Apply a template |
| `J` / `K` | lists, DNS editor | Next / previous row |

Command palette: "Search domains", "Open domain...", "Add DNS record to...",
"Create mailbox", "Check mail DNS for...", "Renew domain...".

## 17. Security and abuse considerations

- **Money safety**: amounts computed server-side from frozen quotes, paid
  before provider actions, balance reserved under a row lock, idempotent
  provider calls, automatic refunds on final failure, reconciliation of
  the provider balance with the ledger (hourly; drift over a threshold
  alerts staff and pauses new orders).
- **Account takeover impact**: auth code reveal, transfer unlock,
  nameserver changes and registrant changes are `sensitive` actions:
  require a recent sign-in (FusionAuth `auth_time` within 10 minutes, else
  `REAUTH_REQUIRED` and the app sends the user through sign-in again), are
  audited, and email the registrant and workspace owners.
- **PII**: contacts encrypted at rest, decrypted only for
  `domain:view_contacts` and provider calls; never in events, logs or
  search indexes.
- **Credentials**: provider API credentials live in the secrets manager
  (OpenBao) and are loaded at startup; the provider adapters run only in
  the core; outbound IP allowlisting at the provider where offered.
- **Mail abuse**: external forwards need recipient confirmation; outbound
  sending limits are the provider's plus Lokkstep's per-mailbox daily cap
  for "Send from Lokkstep"; new workspaces have lower caps for 30 days.
- **DNS abuse**: hosting a zone requires owning the domain here or
  verifying delegation; zones cannot be created for names hosted by
  another workspace (`DNS_ZONE_EXISTS` without revealing who).
- **Fraud**: section 13; repeat-abuse flags; staff review queue.
- **Staff access**: separate platform permissions, every staff action
  audited and visible to the customer when lawful.

## 18. Edge cases

1. Payment succeeds but the domain was registered by someone else in the
   meantime: provider fails with taken -> automatic refund, the order shows
   "Someone registered it first; you were refunded".
2. Payment webhook arrives twice: idempotent by `payment_ref`.
3. Provider times out on register but actually registered: the retry with
   the same idempotency key (or a status check by name before retrying when
   the provider has no idempotency) finds the domain and completes the
   order; never registers twice.
4. Reseller balance too low: `awaiting_funds`, staff alerted; after 48 h
   without a top-up the order is refunded.
5. FX swings between quote and order: the quote is frozen; the risk is
   covered by the FX buffer; price book updates affect new quotes only.
6. Registrant never verifies email: domain suspended by the registrar
   (DNS stops resolving); Lokkstep shows the state and the resend action.
7. IDN with mixed scripts: refused or warned per TLD rules; the Unicode
   form is never displayed without the punycode next to it in the domain
   header.
8. Customer changes nameservers to `custom` while mail is managed here:
   warning that mail records must be recreated at the new DNS host;
   `requiredRecords` shown; mail checks will fail until done.
9. Auto-renew charge succeeds but provider renewal fails for 24 h: refund
   and notify; the domain may enter the renew grace period; staff alert.
10. Domain transferred out by the owner: sync detects `transferred_out`;
    zone and mail stay until the customer removes them or 30 days pass
    (notice sent), then mail is suspended (DNS no longer points here
    anyway).
11. Workspace deletion with active domains: blocked (`ON DELETE RESTRICT`)
    until each domain is transferred out, moved to another workspace the
    owner also owns (`moveDomainToWorkspace`, CL2; same billing owner
    required), or explicitly abandoned (auto-renew off, notices sent).
12. Two zones for the same name in different workspaces: impossible (unique
    live index); the second attempt gets `DNS_ZONE_EXISTS`.
13. SPF already at 10 lookups: mail enable on a hosted zone refuses to
    merge and explains which includes to remove.
14. ACME rate limit reached: hostname stays `issuing` with the reason and
    retries after the limit window.
15. Provider costs drop: new price applies to new quotes after staff
    confirmation if over 10 % change; existing auto-renew notices are not
    re-sent for decreases.

## 19. Test plan

Unit:
- Pricing formula: rounding modes, min margin, multi-currency, fee and FX
  buffer effects, the save-guard that refuses unprofitable rules (property
  tests over random costs).
- Domain name validation, punycode round trip, confusable detection.
- DNS record validation per type, CNAME exclusivity, TXT splitting, SPF
  merge with lookup counting, zone file parse and export round trip.
- Undo inverse computation.
- Notice scheduling (renewal, post-expiry, verification reminders) with a
  fake clock.

Integration (`#[sqlx::test]` with the mock providers):
- Full order flows: register, renew, transfer in (success and auth code
  failure), restore; payment webhook replay; provider timeout with
  idempotent retry; final failure refund; awaiting funds and top-up.
- Balance ledger: concurrent orders cannot over-reserve (50 parallel
  orders against a small balance).
- Fraud limits and review hold.
- DNS change sets with serial conflicts, reconciler diff and retries,
  suspension and restore, templates with conflicts.
- Mail enable on hosted and external zones, checker with a fake resolver,
  mailbox and alias rules, forward confirmation.
- Custom hostnames with a fake ACME server (Pebble in a container behind an
  `#[ignore]` flag; a mock for default CI).
- Sensitive actions require recent auth; contact decrypt audited.
- Staff authorizer separation (a workspace owner cannot call staff
  fields; staff cannot read contact PII without `support_read` rules).

Gateway (Vitest): cloud payment creation with server amounts only, refund,
off-session renewal charge, webhook routing to the core internal endpoint.

Provider adapters: contract test suite run against each real provider's
sandbox environment (manual trigger in CI with sandbox credentials),
covering every trait method.

Web app: search and cart, checkout validation, DNS editor staging and
keyboard flow, history and undo, mail checks display (component tests).

## 20. Task list (one agent each)

| ID | Task | Depends on | Deliverables and acceptance |
| --- | --- | --- | --- |
| CL1 | Cloud core, staff authorizer, policy config | R3 | `cloud_core` migration, `platform_staff` and `PlatformAuthorizer`, permissions and system roles, provider traits with mock implementations, configuration of all regulatory periods with a document `services/api/src/cloud/POLICY.md` citing the ICANN policy sections and registrar agreement clauses each value comes from (verified, with links), contacts service with encryption, tests. |
| CL2 | Registrar adapter and domain lifecycle | CL1, Q1 | First `RegistrarProvider` implementation (search, prices, register, renew, transfer, restore, contacts, privacy, locks, auth codes, nameservers, verification status, balance), TLD catalog sync, domain sync job, `moveDomainToWorkspace`, notices scheduler, contract tests against the provider sandbox. |
| CL3 | Pricing and FX | CL1 | `cloud_pricing` migration, cost sync, FX source, pricing function with property tests, price book job, pending large changes, staff pricing API and preview table, quote signing. |
| CL4 | DNS zones and editor backend | CL1 | `cloud_dns` migration, first `DnsProvider`, validation, change sets, undo, reconciler, drift check, suspension, templates (built-in with verified values, workspace), import/export, delegation verification, GraphQL, tests. |
| CL5 | Mail provider and mail DNS automation | CL4, Q3 | `cloud_mail` migration, `MailProvider` adapter, mail domains, mailboxes, aliases, forwards with confirmation, catch-all, mailbox access and app passwords, SPF merge, DKIM, DMARC, checker job, GraphQL, tests. |
| CL6 | TLS for custom hostnames | CL4, C7 | `cloud_tls` migration, ACME client integration (DNS-01, HTTP-01 route), storage of certificates, internal edge endpoint, renewal job, alerts, tests with a mock ACME and an ignored Pebble test. |
| CL7 | Orders, payments, balance | CL2, CL3 | Order state machine and worker, signed quotes, gateway internal cloud payment and refund endpoints, webhook to core, balance reservation ledger, reconciliation, auto-renew job with off-session charges, mailbox subscription prices, fraud and velocity checks, review hold, tests. |
| CL8 | Abuse handling | CL1, AU5 | `cloud_abuse` migration, public `/abuse` form and endpoint, abuse mailbox ingestion, triage queue API, actions (suspensions, registry hold, forwarding), customer notices and appeals, repeat-offender flags, tests. |
| CL9 | UI: search, checkout, domains, DNS editor, email | CL4, CL5, CL7, T13 | Routes 16.1 (customer side), cart, checkout with agreement, domain tabs, DNS editor with staging, history and templates, mail screens with checks, hostnames tab, shortcuts 16.3, component tests. |
| CL10 | Per-customer AWS accounts | CL1 | `cloud_accounts` migration, `CloudAccountProvider` for AWS Organizations (verified against current AWS docs), baseline as versioned code, status polling, closing queue, settings page behind the flag, tests with a mocked AWS client. |
| CL11 | Staff console | CL3, CL7, CL8 | `/staff/cloud` screens: balance and ledger with top-up recording, orders queue with retry/refund, pricing rules editor with the live "customer pays / Lokkstep keeps" table, TLD catalog switches, abuse queue. |

## 21. Open questions

- Q1. Which reseller platform for the first registrar adapter, and which
  reseller agreement terms (balance currency, minimum deposit, TLD list)?
- Q2. Billing owner for cloud purchases: the workspace owner's billing
  customer (spec), or workspace-level billing customers (needs a billing
  module change)?
- Q3. Which white-label mail provider, and does it support single sign-on
  into webmail and app passwords for SMTP submission?
- Q4. Which TLDs at launch (generic only, or also country codes with local
  presence rules like `.ca` and `.fr`)?
- Q5. Authoritative DNS provider: the registrar's DNS, a cloud DNS service
  in Lokkstep's platform account, or self-hosted? Zone pricing must be in
  the price book if it costs per zone.
- Q6. DNSSEC: offer in v1 (on/off when the DNS provider supports it)?
- Q7. Backup ACME CA and the CA rate limits we design for.
- Q8. Payment fee percentages, fixed fees and FX source for the pricing
  formula (from the current processor contract).
- Q9. Refund policy after registration (registry add grace period) and
  chargeback handling.
- Q10. Which third-party providers get built-in DNS templates?
- Q11. Legal procedure for CSAM and law-enforcement requests, and who at
  Lokkstep is the designated contact.
- Q12. Is a per-workspace AWS account the right unit, or per project /
  environment later?
