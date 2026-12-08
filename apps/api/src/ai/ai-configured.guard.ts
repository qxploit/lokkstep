// Guard placed BEFORE SessionAuthGuard on every /ai route: when the
// assistant is switched off (no ANTHROPIC_API_KEY, or no DATABASE_URL to
// meter usage) the request ends with 503 "AI is not configured" right away,
// so the app can show a clear "not configured yet" state.
import type Anthropic from '@anthropic-ai/sdk'
import { type CanActivate, HttpException, HttpStatus, Inject, Injectable } from '@nestjs/common'
import type { AiErrorBody } from './ai-errors.js'
import { ANTHROPIC_CLIENT } from './anthropic-client.js'
import { AiDatabase } from './database/ai-database.js'

/** Body of the 503 answer; the app matches on the status code and `code`. */
export const AI_NOT_CONFIGURED_BODY: AiErrorBody = {
  statusCode: HttpStatus.SERVICE_UNAVAILABLE,
  code: 'ai_not_configured',
  message: 'AI is not configured on this server.',
}

@Injectable()
export class AiConfiguredGuard implements CanActivate {
  constructor(
    @Inject(ANTHROPIC_CLIENT) private readonly anthropic: Anthropic | null,
    private readonly database: AiDatabase,
  ) {}

  canActivate(): boolean {
    if (!this.anthropic || !this.database.store) {
      throw new HttpException(AI_NOT_CONFIGURED_BODY, HttpStatus.SERVICE_UNAVAILABLE)
    }
    return true
  }
}
