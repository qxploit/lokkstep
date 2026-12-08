// Billing endpoints for the signed-in user (web app Settings > Billing).
// Guards run in order: first "is billing configured" (503 otherwise), then
// the session check (401 otherwise).
import { Body, Controller, Get, HttpCode, Post, UseGuards } from '@nestjs/common'
import {
  ApiBadGatewayResponse,
  ApiBearerAuth,
  ApiConflictResponse,
  ApiCookieAuth,
  ApiOkResponse,
  ApiServiceUnavailableResponse,
  ApiTags,
  ApiUnauthorizedResponse,
} from '@nestjs/swagger'
import { SESSION_COOKIE } from '../auth/access-token.js'
import type { AuthenticatedUser } from '../auth/authenticated-user.js'
import { CurrentUser } from '../auth/current-user.decorator.js'
import { UnauthorizedDto } from '../auth/me.dto.js'
import { SessionAuthGuard } from '../auth/session-auth.guard.js'
import { BillingOverviewDto, CheckoutRequestDto, PlanDto, RedirectUrlDto } from './billing.dto.js'
import { BillingService } from './billing.service.js'
import { BillingConfiguredGuard } from './billing-configured.guard.js'

@ApiTags('billing')
@ApiCookieAuth(SESSION_COOKIE)
@ApiBearerAuth()
@ApiUnauthorizedResponse({ type: UnauthorizedDto })
@ApiServiceUnavailableResponse({ description: 'Billing is not configured on this server.' })
@Controller('billing')
@UseGuards(BillingConfiguredGuard, SessionAuthGuard)
export class BillingController {
  constructor(private readonly billing: BillingService) {}

  /** Active catalog prices from Stripe (cached for a minute). */
  @Get('plans')
  @ApiOkResponse({ type: [PlanDto] })
  @ApiBadGatewayResponse({ description: 'Stripe could not be reached.' })
  listPlans(): Promise<PlanDto[]> {
    return this.billing.listPlans()
  }

  /** The user's current subscription and one-time purchases. */
  @Get('me')
  @ApiOkResponse({ type: BillingOverviewDto })
  getOverview(@CurrentUser() user: AuthenticatedUser): Promise<BillingOverviewDto> {
    return this.billing.getOverview(user)
  }

  /** Creates a Stripe Checkout Session; the client redirects to the returned URL. */
  @Post('checkout')
  @HttpCode(200)
  @ApiOkResponse({ type: RedirectUrlDto })
  @ApiConflictResponse({ description: 'The user already has a live subscription.' })
  createCheckout(
    @CurrentUser() user: AuthenticatedUser,
    @Body() body: CheckoutRequestDto,
  ): Promise<RedirectUrlDto> {
    return this.billing.createCheckout(user, body.lookupKey, body.seats)
  }

  /** Creates a Stripe Customer Portal session; the client redirects to the returned URL. */
  @Post('portal')
  @HttpCode(200)
  @ApiOkResponse({ type: RedirectUrlDto })
  createPortalSession(@CurrentUser() user: AuthenticatedUser): Promise<RedirectUrlDto> {
    return this.billing.createPortalSession(user)
  }
}
