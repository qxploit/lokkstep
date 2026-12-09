// Endpoints of the "bring your own AI key" vault for the signed-in user.
// They need the database and AI_KEYS_MASTER_KEY, not Lokkstep's own
// Anthropic key, so they are not behind AiConfiguredGuard; without the vault
// they answer 503 ai_keys_not_configured (GET /ai/providers still lists the
// registry, without models).
import {
  Body,
  Controller,
  Delete,
  Get,
  HttpCode,
  HttpStatus,
  Param,
  ParseUUIDPipe,
  Post,
  Query,
  UseGuards,
} from '@nestjs/common'
import {
  ApiBadRequestResponse,
  ApiBearerAuth,
  ApiCookieAuth,
  ApiCreatedResponse,
  ApiForbiddenResponse,
  ApiNoContentResponse,
  ApiNotFoundResponse,
  ApiOkResponse,
  ApiServiceUnavailableResponse,
  ApiTags,
  ApiUnauthorizedResponse,
} from '@nestjs/swagger'
import { SESSION_COOKIE } from '../../auth/access-token.js'
import type { AuthenticatedUser } from '../../auth/authenticated-user.js'
import { CurrentUser } from '../../auth/current-user.decorator.js'
import { UnauthorizedDto } from '../../auth/me.dto.js'
import { SessionAuthGuard } from '../../auth/session-auth.guard.js'
import { AiErrorDto } from '../ai.dto.js'
import {
  CreateProviderKeyDto,
  ListProviderKeysQueryDto,
  ProviderKeyDto,
  ProviderSummaryDto,
} from './provider-keys.dto.js'
import { ProviderKeysService } from './provider-keys.service.js'

@ApiTags('ai')
@ApiCookieAuth(SESSION_COOKIE)
@ApiBearerAuth()
@ApiUnauthorizedResponse({ type: UnauthorizedDto })
@ApiServiceUnavailableResponse({
  type: AiErrorDto,
  description: 'The key vault is not configured (ai_keys_not_configured).',
})
@Controller('ai')
@UseGuards(SessionAuthGuard)
export class ProviderKeysController {
  constructor(private readonly keys: ProviderKeysService) {}

  /**
   * Adds one of your own provider API keys. The key is checked with the
   * provider first, then stored encrypted; the answer (and every later one)
   * only shows its label and last 4 characters.
   */
  @Post('keys')
  @ApiCreatedResponse({ type: ProviderKeyDto })
  @ApiBadRequestResponse({
    type: AiErrorDto,
    description: 'The provider rejected the key (ai_key_rejected, ai_key_billing).',
  })
  @ApiForbiddenResponse({
    type: AiErrorDto,
    description: 'Missing ai_keys:manage in the workspace.',
  })
  addKey(
    @CurrentUser() user: AuthenticatedUser,
    @Body() body: CreateProviderKeyDto,
  ): Promise<ProviderKeyDto> {
    return this.keys.addKey(user, body)
  }

  /** Your personal keys, or a workspace's keys with ?workspaceId= (metadata only). */
  @Get('keys')
  @ApiOkResponse({ type: [ProviderKeyDto] })
  listKeys(
    @CurrentUser() user: AuthenticatedUser,
    @Query() query: ListProviderKeysQueryDto,
  ): Promise<ProviderKeyDto[]> {
    return this.keys.listKeys(user, query.workspaceId)
  }

  /** Revokes a key: it stops working at once and its encrypted material is erased. */
  @Delete('keys/:id')
  @HttpCode(HttpStatus.NO_CONTENT)
  @ApiNoContentResponse()
  @ApiNotFoundResponse({ type: AiErrorDto })
  async revokeKey(
    @CurrentUser() user: AuthenticatedUser,
    @Param('id', new ParseUUIDPipe()) id: string,
  ): Promise<void> {
    await this.keys.revokeKey(user, id)
  }

  /** Supported providers, with the models your key can use when you have one. */
  @Get('providers')
  @ApiOkResponse({ type: [ProviderSummaryDto] })
  listProviders(
    @CurrentUser() user: AuthenticatedUser,
    @Query() query: ListProviderKeysQueryDto,
  ): Promise<ProviderSummaryDto[]> {
    return this.keys.listProviders(user, query.workspaceId)
  }
}
