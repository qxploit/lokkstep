// Request and response shapes of /ai/keys and /ai/providers. The API key is
// accepted once, in CreateProviderKeyDto, and appears in no response type.
import { ApiProperty, ApiPropertyOptional } from '@nestjs/swagger'
import { IsIn, IsOptional, IsString, IsUUID, Matches, MaxLength, MinLength } from 'class-validator'
import { PROVIDER_IDS } from './providers/provider-registry.js'

export class CreateProviderKeyDto {
  @ApiProperty({ enum: PROVIDER_IDS })
  @IsIn(PROVIDER_IDS)
  provider: string

  @ApiProperty({ maxLength: 80, example: 'Personal OpenAI' })
  @IsString()
  @MinLength(1)
  @MaxLength(80)
  label: string

  @ApiProperty({
    description:
      'The API key from your own provider account. Checked with the provider, stored encrypted, never shown again.',
    writeOnly: true,
  })
  @IsString()
  @MinLength(8)
  @MaxLength(512)
  // One token, printable ASCII only: keys never contain spaces or line breaks.
  @Matches(/^\s*[\x21-\x7e]+\s*$/, { message: 'apiKey must be a single API key.' })
  apiKey: string

  @ApiPropertyOptional({
    description:
      'Store the key for a workspace (requires ai_keys:manage there). Omit for a personal key.',
  })
  @IsOptional()
  @IsUUID()
  workspaceId?: string
}

export class ListProviderKeysQueryDto {
  @ApiPropertyOptional({ description: "List this workspace's keys instead of your personal keys." })
  @IsOptional()
  @IsUUID()
  workspaceId?: string
}

export class ProviderKeyDto {
  @ApiProperty()
  id: string

  @ApiProperty({ enum: PROVIDER_IDS })
  provider: string

  @ApiProperty()
  label: string

  @ApiProperty({ description: 'Last 4 characters of the key, for recognising it.' })
  lastFour: string

  @ApiProperty({ type: String, nullable: true, description: 'null for a personal key.' })
  workspaceId: string | null

  @ApiProperty()
  createdAt: string

  @ApiProperty({ type: String, nullable: true })
  lastUsedAt: string | null
}

export class ProviderSummaryDto {
  @ApiProperty({ enum: PROVIDER_IDS })
  id: string

  @ApiProperty()
  name: string

  @ApiProperty({ description: "The provider's official API reference." })
  docsUrl: string

  @ApiProperty({ description: 'True when you have a usable key for this provider.' })
  hasKey: boolean

  @ApiProperty({
    type: [String],
    nullable: true,
    description:
      'Model ids your key can use (cached 5 minutes); null without a key or when the list failed.',
  })
  models: string[] | null
}
