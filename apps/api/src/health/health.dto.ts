// Response shapes of the health endpoints. They are classes (not types)
// so @nestjs/swagger can describe them in the OpenAPI document.
import { ApiProperty, ApiPropertyOptional } from '@nestjs/swagger'

/** Body of GET /health: the gateway's own status. */
export class GatewayHealthDto {
  @ApiProperty({ example: 'ok', enum: ['ok'] })
  status: 'ok'

  @ApiProperty({ example: '@lokkstep/api' })
  service: string

  @ApiProperty({ description: 'Seconds since the gateway process started.', example: 42 })
  uptimeSeconds: number

  @ApiProperty({ description: 'Server time, ISO 8601.', example: '2026-12-08T12:00:00.000Z' })
  timestamp: string
}

/** Body of GET /health/core: what the Rust core's /ready endpoint answered. */
export class CoreHealthDto {
  @ApiProperty({
    description: 'up: core answered ready. down: core answered not ready. unreachable: no answer.',
    enum: ['up', 'down', 'unreachable'],
  })
  status: 'up' | 'down' | 'unreachable'

  @ApiProperty({ description: 'URL that was probed.', example: 'http://localhost:8080/ready' })
  url: string

  @ApiProperty({ description: 'Round trip time of the probe in milliseconds.', example: 12 })
  latencyMs: number

  @ApiPropertyOptional({
    description: 'HTTP status returned by the core, when it answered.',
    example: 200,
  })
  httpStatus?: number

  @ApiPropertyOptional({ description: "JSON body returned by the core's /ready endpoint." })
  core?: unknown

  @ApiPropertyOptional({ description: 'Why the core could not be reached.' })
  error?: string
}
