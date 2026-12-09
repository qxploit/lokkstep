// AI assistant feature: streams Claude replies to signed-in users through
// the Anthropic API, and meters usage against per-plan monthly quotas in the
// `ai` Postgres schema. The user's plan comes from the billing tables.
// It also hosts the "bring your own key" vault (src/ai/keys): users store
// their own provider keys encrypted and chat through them outside the quota.
import { Module } from '@nestjs/common'
import { AuthModule } from '../auth/auth.module.js'
import { BillingModule } from '../billing/billing.module.js'
import { type AiConfig, aiConfig } from '../config/ai.config.js'
import { AiController } from './ai.controller.js'
import { AiChatService } from './ai-chat.service.js'
import { AiConfiguredGuard } from './ai-configured.guard.js'
import { AiUsageService } from './ai-usage.service.js'
import { ANTHROPIC_CLIENT, createAnthropicClient } from './anthropic-client.js'
import { AiDatabase } from './database/ai-database.js'
import { ByoChatService } from './keys/byo-chat.service.js'
import { ProviderKeysController } from './keys/provider-keys.controller.js'
import { ProviderKeysService } from './keys/provider-keys.service.js'
import { PROVIDER_FETCH } from './keys/providers/provider-http.js'
import { AI_KEY_VAULT, createSecretVault } from './keys/vault/create-secret-vault.js'

@Module({
  // AuthModule: SessionAuthGuard. BillingModule: BillingDatabase (plans).
  imports: [AuthModule, BillingModule],
  controllers: [AiController, ProviderKeysController],
  providers: [
    {
      provide: ANTHROPIC_CLIENT,
      inject: [aiConfig.KEY],
      useFactory: (config: AiConfig) => createAnthropicClient(config),
    },
    AiDatabase,
    AiConfiguredGuard,
    AiUsageService,
    AiChatService,
    {
      provide: AI_KEY_VAULT,
      inject: [aiConfig.KEY],
      useFactory: (config: AiConfig) => createSecretVault(config),
    },
    // Node's built-in fetch; a provider so tests can replace it.
    { provide: PROVIDER_FETCH, useValue: (...args: Parameters<typeof fetch>) => fetch(...args) },
    ProviderKeysService,
    ByoChatService,
  ],
})
export class AiModule {}
