// POST /billing/webhooks: where Stripe delivers events. Public (Stripe has
// no session cookie); authenticity comes from the Stripe-Signature header,
// checked against the raw request body in BillingWebhookService.
//
// The raw body is available because main.ts creates the app with
// `rawBody: true`. The request is read with @Req() instead of @Body(): the
// parsed JSON must not be used for anything before the signature is checked.
import { Controller, Headers, HttpCode, Post, type RawBodyRequest, Req } from '@nestjs/common'
import { ApiBadRequestResponse, ApiOkResponse, ApiTags } from '@nestjs/swagger'
import { WebhookAckDto } from './billing.dto.js'
import { BillingWebhookService } from './billing-webhook.service.js'

/** The only part of the request this controller reads besides headers. */
type WebhookRequest = RawBodyRequest<{ headers: Record<string, unknown> }>

@ApiTags('billing')
@Controller('billing/webhooks')
export class BillingWebhookController {
  constructor(private readonly webhooks: BillingWebhookService) {}

  @Post()
  @HttpCode(200)
  @ApiOkResponse({ type: WebhookAckDto })
  @ApiBadRequestResponse({ description: 'Missing or invalid Stripe-Signature.' })
  async receive(
    @Req() request: WebhookRequest,
    @Headers('stripe-signature') signature: string | undefined,
  ): Promise<WebhookAckDto> {
    await this.webhooks.handleDelivery(request.rawBody, signature)
    return { received: true }
  }
}
