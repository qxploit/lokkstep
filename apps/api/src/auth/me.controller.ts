// GET /me: who is signed in. The web app calls it on load to know whether
// to show itself or send the user to the sign-in page.
import { Controller, Get, UseGuards } from '@nestjs/common'
import {
  ApiBearerAuth,
  ApiCookieAuth,
  ApiOkResponse,
  ApiTags,
  ApiUnauthorizedResponse,
} from '@nestjs/swagger'
import { SESSION_COOKIE } from './access-token.js'
import type { AuthenticatedUser } from './authenticated-user.js'
import { CurrentUser } from './current-user.decorator.js'
import { MeDto, UnauthorizedDto } from './me.dto.js'
import { SessionAuthGuard } from './session-auth.guard.js'

@ApiTags('auth')
@ApiCookieAuth(SESSION_COOKIE)
@ApiBearerAuth()
@Controller('me')
@UseGuards(SessionAuthGuard)
export class MeController {
  /** Returns the user of the verified access token. */
  @Get()
  @ApiOkResponse({ type: MeDto })
  @ApiUnauthorizedResponse({ type: UnauthorizedDto })
  getMe(@CurrentUser() user: AuthenticatedUser): MeDto {
    return { id: user.id, email: user.email, roles: user.roles }
  }
}
