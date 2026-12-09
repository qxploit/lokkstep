# Bring your own AI keys

Users can add API keys from their **own** AI provider accounts and chat through them in Lokkstep. The provider bills the key owner directly. These calls do not count against the Lokkstep plan quota, and Lokkstep neither pays for them nor charges for them.

The code is in `src/ai/keys/`:

| Path | What it does |
|---|---|
| `vault/key-wrapper.ts` | The master key seam (`KeyWrapper`) and `LocalMasterKeyWrapper` (master key from the environment) |
| `vault/secret-vault.ts` | Envelope encryption with AES-256-GCM |
| `vault/create-secret-vault.ts` | Builds the vault from `AI_KEYS_MASTER_KEY`, or switches it off |
| `providers/provider-registry.ts` | Supported providers: endpoints, auth headers, verification call, models list |
| `providers/provider-protocols.ts` | Request builders, and normalization of each streaming format |
| `providers/sse-parser.ts` | Server-Sent Events reader for provider streams |
| `providers/provider-http.ts` | Provider error mapping and key redaction |
| `provider-keys.service.ts` | Add (verify, then store), list, revoke and resolve keys, plus permissions |
| `byo-chat.service.ts` | `POST /ai/chat` with a `keyId` |
| `database/` | `ai.provider_keys` store, and the read-only view of workspace roles |

## Endpoints

All of them require a signed-in user (`SessionAuthGuard`: session cookie or Bearer token).

| Method and path | Body or query | Answer |
|---|---|---|
| `POST /ai/keys` | `{ provider, label, apiKey, workspaceId? }` | 201 with metadata `{ id, provider, label, lastFour, workspaceId, createdAt, lastUsedAt }`. The key is first checked with the provider. 400 `ai_key_rejected` or `ai_key_billing` when the provider refuses it, 502 `ai_key_verification_failed` when the provider cannot be reached. |
| `GET /ai/keys` | `?workspaceId=` (optional) | Your active personal keys, or the workspace's keys. Metadata only. |
| `DELETE /ai/keys/:id` | | 204. The key stops working at once and its encrypted material is erased. |
| `GET /ai/providers` | `?workspaceId=` (optional) | Every provider: `{ id, name, docsUrl, hasKey, models }`. `models` lists the models your newest key for that provider can use (cached 5 minutes per key). It is `null` when you have no key for that provider or the list failed. |
| `POST /ai/chat` | existing body plus `{ keyId, model }` | The same SSE events as the Lokkstep assistant (`thinking`, `delta`, `done`, `error`). `done` has `byo: true`, `provider`, `quota: null` and `costEstimateUsd: null`. |

A BYO chat:

- skips the plan quota check and is never counted in `GET /ai/usage`. It is still recorded in `ai.usage_events` with `byo = true`, `provider`, `provider_key_id` and a cost of 0.
- sends no Lokkstep system prompt, because the user pays for every input token. Only the client's optional `system` text is sent.
- does not need `ANTHROPIC_API_KEY`. It needs `DATABASE_URL` and `AI_KEYS_MASTER_KEY`.
- reports a provider rate limit as 503 `ai_rate_limited`, never as 429. In the app, 429 means the Lokkstep quota is used up.

Errors use the codes listed in `AiErrorDto`. Without the vault, the key routes answer 503 `ai_keys_not_configured`, and `GET /ai/providers` still returns the registry but every `models` value is `null`.

## Vault and encryption

Every key gets **envelope encryption**:

1. A random 256-bit data key is generated for this one secret.
2. The API key is encrypted with AES-256-GCM: 12-byte random nonce, 16-byte authentication tag.
3. The data key is wrapped (encrypted with AES-256-GCM) under the master key, then wiped from memory.
4. The row in `ai.provider_keys` stores `ciphertext`, `iv`, `auth_tag`, `wrapped_data_key`, `key_version` and `last_four`.

The associated data (AAD) is `key id + owner + workspace + provider`. Encrypted bytes copied into another row cannot be decrypted. Any changed bit in the ciphertext, nonce, tag or wrapped key makes decryption fail.

`key_version` names the master key that wrapped the data key. For a local key it is `local-` followed by the first 16 hex characters of the key's SHA-256. If the master key changes, old rows fail with a clear "unknown key version" error instead of garbage output.

Keys are decrypted only when needed (a chat, or listing models), into a local variable, and sent to the provider in a header, never in a URL. They are never logged, never put in error messages (provider error texts are redacted), and never returned after creation. Responses show only the label and the last 4 characters.

Revoking sets `revoked_at` and empties `ciphertext` and `wrapped_data_key` (crypto-shredding). The row stays for history.

### Master key setup

```sh
# 32 random bytes, base64 (44 characters)
openssl rand -base64 32
# or
node -e "console.log(require('node:crypto').randomBytes(32).toString('base64'))"
```

Put the value in `AI_KEYS_MASTER_KEY` in `apps/api/.env` (untracked) or in the secrets manager. Never commit it, and never reuse it across environments.

- **Not set:** the vault is off. A warning is logged at startup, and the key routes answer 503. The rest of the gateway, including the Lokkstep assistant, keeps working.
- **Malformed:** the vault is off and an error is logged that describes the expected format. The value itself is never logged.
- **Lost:** every stored key becomes unreadable, and users have to add their keys again. Back the value up in the secrets manager.
- **Rotation:** for now, set a new value and ask users to add their keys again. A rotation job will re-wrap the data keys.

### Moving to AWS KMS

`KeyWrapper` is the only thing that touches the master key. To use KMS, write a `KmsKeyWrapper` that implements:

- `wrapDataKey`, with KMS `Encrypt` (or switch to `GenerateDataKey`)
- `unwrapDataKey`, with KMS `Decrypt`
- `currentKeyVersion`, for example `kms:<key ARN>`

Then build the vault with it in `create-secret-vault.ts`. Rows written under the local key keep `local-...` versions. Keep a `LocalMasterKeyWrapper` for those during the migration, or re-wrap them.

## Workspace keys

A key with a `workspaceId` belongs to the workspace, not to one person. Workspace roles are read, never written, from the core's `public.workspace_members`.

| Permission | Allows | Roles today |
|---|---|---|
| `ai_keys:use` | Chat through a workspace key, list the workspace's keys and models | owner, admin |
| `ai_keys:manage` | Add a workspace key, revoke any workspace key | owner, admin |

The member who added a workspace key can always revoke it. Non-members get 404, so a workspace's keys are not revealed. Members without the permission get 403 `ai_key_forbidden`. The mapping is defined in one place, `database/workspace-roles.ts`, and the RBAC module (`docs/specs/01-rbac-positions.md`) will replace it.

Personal keys are usable and visible only to the user who added them.

## Providers

Checked against each provider's official API reference on 2026-12-08. Keys are always sent in a header.

| Id | Provider | Chat endpoint (streaming) | Key header | Check on add |
|---|---|---|---|---|
| `anthropic` | Anthropic | `POST https://api.anthropic.com/v1/messages` | `x-api-key`, plus `anthropic-version: 2023-06-01` | `GET /v1/models` |
| `openai` | OpenAI | `POST https://api.openai.com/v1/chat/completions` | `Authorization: Bearer` | `GET /v1/models` |
| `gemini` | Google Gemini API | `POST https://generativelanguage.googleapis.com/v1beta/models/{model}:streamGenerateContent?alt=sse` | `x-goog-api-key` | `GET /v1beta/models` |
| `mistral` | Mistral AI | `POST https://api.mistral.ai/v1/chat/completions` | `Authorization: Bearer` | `GET /v1/models` |
| `xai` | xAI | `POST https://api.x.ai/v1/chat/completions` | `Authorization: Bearer` | `GET /v1/models` |
| `deepseek` | DeepSeek | `POST https://api.deepseek.com/chat/completions` | `Authorization: Bearer` | `GET /models` |
| `cohere` | Cohere | `POST https://api.cohere.com/v2/chat` | `Authorization: Bearer` | `GET /v1/models` |
| `groq` | Groq | `POST https://api.groq.com/openai/v1/chat/completions` | `Authorization: Bearer` | `GET /openai/v1/models` |
| `together` | Together AI | `POST https://api.together.ai/v1/chat/completions` | `Authorization: Bearer` | `GET /v1/models` |
| `openrouter` | OpenRouter | `POST https://openrouter.ai/api/v1/chat/completions` | `Authorization: Bearer` | `GET /api/v1/key` (the models list is public, so it cannot prove a key) |

Streaming formats, normalized into the gateway's `thinking` / `delta` / `done` / `error` events:

- **Anthropic:** named events. Text comes from `content_block_delta` `text_delta`. Input tokens come from `message_start` (cache reads and writes are counted as input). Output tokens and the stop reason come from `message_delta`. A thinking block becomes `thinking`.
- **OpenAI-compatible** (OpenAI, Mistral, xAI, DeepSeek, Groq, Together, OpenRouter): `data:` chunks ending with `[DONE]`. Text comes from `choices[0].delta.content`. Reasoning fields (`reasoning_content`, `reasoning`) become `thinking`. `stream_options.include_usage` is sent only where the provider documents it (OpenAI, xAI, DeepSeek, Groq). Usage is read from whichever chunk carries it: a final chunk with empty `choices`, the last content chunk (DeepSeek), or `x_groq.usage`. OpenRouter keep-alive comments are skipped, and its in-stream `error` chunks become an `error` event.
- **Gemini:** `data:` chunks. Text comes from `candidates[0].content.parts[].text`; parts flagged `thought` become `thinking` and are not shown. Usage comes from `usageMetadata`, with thinking tokens counted as output.
- **Cohere:** chat v2 events. Text comes from `content-delta`. The stop reason and usage come from `message-end` (`billed_units`).

To add a provider, add an entry to `PROVIDERS` in `provider-registry.ts`. If it speaks a new streaming dialect, also add a request builder and a normalizer in `provider-protocols.ts`, and a test in `provider-keys.spec.ts`.

## Compliance rules

These follow the providers' terms reviewed in the company research notes (bring-your-own AI keys and agent sandboxes):

- **Allowed:** a user, or a workspace, adds a key from an account they own, and the provider bills that account. The key is used only for its owner, or for members of the owning workspace who hold `ai_keys:use`.
- **Never resell:** Lokkstep adds no markup, charges nothing for BYO calls and records their cost as 0.
- **Never share or pool keys:** a key is never used for another user or another workspace, never rotated across accounts, and never used to get around provider rate limits.
- **Never offer "Sign in with ChatGPT", "Sign in with Claude" or "Sign in with Google":** consumer subscription logins are not supported, and Lokkstep never collects, stores or forwards consumer session tokens. API keys only.
- **No provider branding as ours:** provider names appear as plain text so users can pick one, never in Lokkstep branding.
- Data sent with a BYO key follows that provider's own terms and retention. Disclose this in the product terms. Google's Gemini API terms also require users to be 18 or older, and apps in the EEA, Switzerland and the UK must use paid services only.

## Tests

`src/ai/keys/provider-keys.spec.ts` (Vitest, `fetch` mocked, in-memory stores) covers:

- encryption round trip, a fresh data key per secret, and tamper detection on ciphertext, tag, nonce, wrapped key and associated data
- a wrong master key, and master key parsing
- the key never appearing in responses, SSE events or logs
- verify on add for every provider, and a rejected or unreachable provider
- listing and revoking
- personal and workspace permissions
- the quota bypass and `byo` usage recording
- error mapping
- the SSE parser
- stream normalization for Anthropic, all seven OpenAI-compatible providers, Gemini and Cohere

## Migration

`drizzle-ai/0001_byo_provider_keys.sql` creates `ai.provider_keys` and adds `byo`, `provider` and `provider_key_id` to `ai.usage_events`. Apply it with `bun run db:migrate:ai`.
