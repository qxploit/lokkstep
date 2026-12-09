// Guard placed BEFORE SessionAuthGuard on the assistant routes: when the
// assistant is switched off (no ANTHROPIC_API_KEY, or no DATABASE_URL to
// meter usage) the request ends with 503 "AI is not configured" right away,
// so the app can show a clear "not configured yet" state.
//
// A chat that names one of the user's own keys (`keyId` in the body) does
// not need Lokkstep's Anthropic key, only the database: it is let through
// and the key vault answers for itself (503 ai_keys_not_configured).
import type Anthropic from '@anthropic-ai/sdk'
import {
  type CanActivate,
  type ExecutionContext,
  HttpException,
  HttpStatus,
  Inject,
  Injectable,
} from '@nestjs/common'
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

  canActivate(context?: ExecutionContext): boolean {
    const body = context?.switchToHttp().getRequest<{ body?: unknown }>().body
    const usesOwnKey =
      typeof body === 'object' &&
      body !== null &&
      typeof (body as { keyId?: unknown }).keyId === 'string'
    if (usesOwnKey && this.database.store) return true
    if (!this.anthropic || !this.database.store) {
      throw new HttpException(AI_NOT_CONFIGURED_BODY, HttpStatus.SERVICE_UNAVAILABLE)
    }
    return true
  }
}
