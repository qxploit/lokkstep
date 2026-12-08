// Request and response shapes of the /ai endpoints, validated by the global
// ValidationPipe and documented in OpenAPI.
import { ApiProperty, ApiPropertyOptional } from '@nestjs/swagger'
import { Type } from 'class-transformer'
import {
  ArrayMaxSize,
  ArrayMinSize,
  IsArray,
  IsIn,
  IsOptional,
  IsString,
  MaxLength,
  MinLength,
  ValidateNested,
} from 'class-validator'
import { AI_PLANS, type AiPlan, type AiTier } from '../config/ai.config.js'

/** Longest single message accepted, in characters (roughly 25K tokens). */
export const MAX_MESSAGE_CHARACTERS = 100_000
/** Most messages one conversation may send; older turns should be dropped by the client. */
export const MAX_MESSAGES = 200
/** Longest client instruction text accepted in `system`. */
export const MAX_CLIENT_SYSTEM_CHARACTERS = 4_000

export class ChatMessageDto {
  /**
   * Only user and assistant turns: clients cannot send `system` messages,
   * which would carry operator authority over the server's instructions.
   */
  @ApiProperty({ enum: ['user', 'assistant'] })
  @IsIn(['user', 'assistant'])
  role: 'user' | 'assistant'

  @ApiProperty({ maxLength: MAX_MESSAGE_CHARACTERS })
  @IsString()
  @MinLength(1)
  @MaxLength(MAX_MESSAGE_CHARACTERS)
  content: string
}

export class ChatRequestDto {
  @ApiProperty({
    type: [ChatMessageDto],
    description: 'The conversation so far, oldest first; the last message must be from the user.',
  })
  @IsArray()
  @ArrayMinSize(1)
  @ArrayMaxSize(MAX_MESSAGES)
  @ValidateNested({ each: true })
  @Type(() => ChatMessageDto)
  messages: ChatMessageDto[]

  @ApiPropertyOptional({
    enum: ['default', 'fast'],
    description: 'default = most capable model, fast = quicker and cheaper model.',
  })
  @IsOptional()
  @IsIn(['default', 'fast'])
  tier?: AiTier

  @ApiPropertyOptional({
    maxLength: MAX_CLIENT_SYSTEM_CHARACTERS,
    description:
      'Extra instructions added AFTER the server system prompt. They cannot replace or override it.',
  })
  @IsOptional()
  @IsString()
  @MaxLength(MAX_CLIENT_SYSTEM_CHARACTERS)
  system?: string
}

export class AiUsageDto {
  @ApiProperty({ enum: AI_PLANS })
  plan: AiPlan

  @ApiProperty({ description: 'Start of the current quota period (first day of the month, UTC).' })
  periodStart: string

  @ApiProperty({ description: 'When the quota resets (first day of next month, UTC).' })
  resetsAt: string

  @ApiProperty({ description: 'Monthly token quota of the plan.' })
  quotaTokens: number

  @ApiProperty({ description: 'Tokens counted against the quota this month.' })
  usedTokens: number

  @ApiProperty()
  remainingTokens: number

  @ApiProperty()
  inputTokens: number

  @ApiProperty()
  outputTokens: number

  @ApiProperty()
  cacheCreationInputTokens: number

  @ApiProperty()
  cacheReadInputTokens: number

  @ApiProperty({ description: 'Number of assistant replies this month.' })
  requests: number

  @ApiProperty({ description: 'Estimated cost at list prices, in US dollars (not an invoice).' })
  costEstimateUsd: number
}

export class AiErrorDto {
  @ApiProperty()
  statusCode: number

  @ApiProperty({
    example: 'ai_quota_exhausted',
    description:
      'Stable code: ai_not_configured, ai_quota_exhausted, ai_rate_limited, ai_overloaded, ai_invalid_request, ai_misconfigured, ai_unreachable, ai_upstream_error, ai_metering_unavailable.',
  })
  code: string

  @ApiProperty()
  message: string
}
