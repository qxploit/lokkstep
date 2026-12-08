// Request and response shapes of the billing endpoints, as classes so the
// validation pipe can check requests and @nestjs/swagger can document them.
import { ApiProperty } from '@nestjs/swagger'
import { IsIn, IsInt, IsOptional, IsString, Max, Min } from 'class-validator'
import { CATALOG_LOOKUP_KEYS, DEFAULT_SEATS, MAX_SEATS } from './billing-catalog.js'

/** One purchasable price, as listed by GET /billing/plans. */
export class PlanDto {
  @ApiProperty({ description: 'Stripe price lookup key.', example: 'lokkstep_business_yearly' })
  lookupKey: string

  @ApiProperty({
    description: 'Stripe product Id; monthly and yearly prices of one plan share it.',
    example: 'lokkstep_business',
  })
  productId: string

  @ApiProperty({ description: 'Product name shown to the customer.', example: 'Lokkstep Business' })
  productName: string

  @ApiProperty({ description: 'Product description.', nullable: true, type: String })
  description: string | null

  @ApiProperty({
    description:
      'Price per seat (recurring) or per unit, in the smallest currency unit (cents); null for non-flat prices.',
    nullable: true,
    type: Number,
    example: 96000,
  })
  unitAmount: number | null

  @ApiProperty({ description: 'ISO currency code, lower case.', example: 'usd' })
  currency: string

  @ApiProperty({ enum: ['recurring', 'one_time'] })
  type: 'recurring' | 'one_time'

  @ApiProperty({
    description: 'Billing interval of recurring prices.',
    nullable: true,
    enum: ['day', 'week', 'month', 'year'],
  })
  interval: string | null

  @ApiProperty({
    description: 'Number of intervals between charges.',
    nullable: true,
    type: Number,
  })
  intervalCount: number | null

  @ApiProperty({
    description:
      'Whether tax is added on top (exclusive), included, or follows the account default.',
    nullable: true,
    enum: ['exclusive', 'inclusive', 'unspecified'],
  })
  taxBehavior: string | null

  @ApiProperty({ description: 'Free trial length in days, 0 when the plan has none.', example: 0 })
  trialPeriodDays: number
}

/** The user's current subscription, from the local copy kept by webhooks. */
export class SubscriptionDto {
  @ApiProperty({ example: 'active' })
  status: string

  @ApiProperty({ nullable: true, type: String, example: 'lokkstep_business_yearly' })
  priceLookupKey: string | null

  @ApiProperty({ description: 'Number of seats paid for.', example: 3 })
  seats: number

  @ApiProperty({ nullable: true, type: String, format: 'date-time' })
  currentPeriodEnd: string | null

  @ApiProperty()
  cancelAtPeriodEnd: boolean
}

/** A one-time purchase. */
export class PurchaseDto {
  @ApiProperty({ example: 'lokkstep_setup_once' })
  productLookupKey: string

  @ApiProperty({
    enum: ['pending', 'processing', 'paid', 'failed', 'expired', 'refunded', 'disputed'],
  })
  status: string

  @ApiProperty({ nullable: true, type: Number })
  amountTotal: number | null

  @ApiProperty({ nullable: true, type: String })
  currency: string | null

  @ApiProperty({ nullable: true, type: String, format: 'date-time' })
  createdAt: string | null
}

/** Body of GET /billing/me. */
export class BillingOverviewDto {
  @ApiProperty({ description: 'True once a Stripe customer exists for this user.' })
  hasBillingAccount: boolean

  @ApiProperty({ type: SubscriptionDto, nullable: true })
  subscription: SubscriptionDto | null

  @ApiProperty({ type: [PurchaseDto] })
  purchases: PurchaseDto[]
}

/** Body of POST /billing/checkout. */
export class CheckoutRequestDto {
  @ApiProperty({ description: 'Lookup key of the price to buy.', enum: CATALOG_LOOKUP_KEYS })
  @IsString()
  @IsIn(CATALOG_LOOKUP_KEYS)
  lookupKey: string

  @ApiProperty({
    description:
      'Seats to start with for a subscription (the customer can still change it in Checkout). Ignored for one-time purchases.',
    required: false,
    minimum: 1,
    maximum: MAX_SEATS,
    default: DEFAULT_SEATS,
  })
  @IsOptional()
  @IsInt()
  @Min(1)
  @Max(MAX_SEATS)
  seats?: number
}

/** Answer of POST /billing/checkout and POST /billing/portal: where to send the browser. */
export class RedirectUrlDto {
  @ApiProperty({ example: 'https://checkout.stripe.com/c/pay/cs_test_...' })
  url: string
}

/** Answer of POST /billing/webhooks. */
export class WebhookAckDto {
  @ApiProperty({ example: true })
  received: boolean
}
