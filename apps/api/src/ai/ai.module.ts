// AI assistant feature: streams Claude replies to signed-in users through
// the Anthropic API, and meters usage against per-plan monthly quotas in the
// `ai` Postgres schema. The user's plan comes from the billing tables.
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

@Module({
  // AuthModule: SessionAuthGuard. BillingModule: BillingDatabase (plans).
  imports: [AuthModule, BillingModule],
  controllers: [AiController],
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
  ],
})
export class AiModule {}
