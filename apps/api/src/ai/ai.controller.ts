// Assistant endpoints for the signed-in user. Guards run in order: first
// "is the assistant configured" (503 otherwise), then the session (401).
import { Body, Controller, Get, Post, Res, UseGuards } from '@nestjs/common'
import {
  ApiBadRequestResponse,
  ApiBearerAuth,
  ApiCookieAuth,
  ApiOkResponse,
  ApiProduces,
  ApiServiceUnavailableResponse,
  ApiTags,
  ApiTooManyRequestsResponse,
  ApiUnauthorizedResponse,
} from '@nestjs/swagger'
import { SESSION_COOKIE } from '../auth/access-token.js'
import type { AuthenticatedUser } from '../auth/authenticated-user.js'
import { CurrentUser } from '../auth/current-user.decorator.js'
import { UnauthorizedDto } from '../auth/me.dto.js'
import { SessionAuthGuard } from '../auth/session-auth.guard.js'
import { AiErrorDto, AiUsageDto, ChatRequestDto } from './ai.dto.js'
import { AiChatService } from './ai-chat.service.js'
import { AiConfiguredGuard } from './ai-configured.guard.js'
import { AiUsageService } from './ai-usage.service.js'
import { ByoChatService } from './keys/byo-chat.service.js'
import { createSseSink, type StreamableResponse } from './sse-response.js'

@ApiTags('ai')
@ApiCookieAuth(SESSION_COOKIE)
@ApiBearerAuth()
@ApiUnauthorizedResponse({ type: UnauthorizedDto })
@ApiServiceUnavailableResponse({
  type: AiErrorDto,
  description: 'AI is not configured (ai_not_configured), or the AI service is busy.',
})
@Controller('ai')
@UseGuards(AiConfiguredGuard, SessionAuthGuard)
export class AiController {
  constructor(
    private readonly chat: AiChatService,
    private readonly byoChat: ByoChatService,
    private readonly usage: AiUsageService,
  ) {}

  /**
   * Streams the assistant's reply as Server-Sent Events: `thinking`, then
   * `delta` events with text, then one `done` event with usage and stop
   * reason (or an `error` event if the reply fails midway). Closing the
   * connection stops the reply upstream. With `keyId` and `model`, the
   * reply comes from the provider of the user's own key instead, without
   * counting against the plan quota (`done` then has `byo: true`).
   */
  @Post('chat')
  @ApiProduces('text/event-stream')
  @ApiOkResponse({ description: 'SSE stream of thinking / delta / done / error events.' })
  @ApiBadRequestResponse({ type: AiErrorDto })
  @ApiTooManyRequestsResponse({
    type: AiErrorDto,
    description:
      'Monthly quota used up (code ai_quota_exhausted, with plan, quota and reset date).',
  })
  async chatStream(
    @CurrentUser() user: AuthenticatedUser,
    @Body() body: ChatRequestDto,
    // @Res(): the handler writes the stream itself. Exceptions thrown before
    // the stream opens still go through Nest's normal JSON error answer.
    @Res() response: StreamableResponse,
  ): Promise<void> {
    const sink = createSseSink(response)
    if (body.keyId) await this.byoChat.streamChat(user, body, sink)
    else await this.chat.streamChat(user, body, sink)
  }

  /** This month's assistant usage and the plan's quota. */
  @Get('usage')
  @ApiOkResponse({ type: AiUsageDto })
  getUsage(@CurrentUser() user: AuthenticatedUser): Promise<AiUsageDto> {
    return this.usage.getMonthlyUsage(user)
  }
}
