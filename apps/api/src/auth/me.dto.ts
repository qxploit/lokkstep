// Response shapes of the auth endpoints, as classes so @nestjs/swagger can
// describe them in the OpenAPI document.
import { ApiProperty } from '@nestjs/swagger'

/** Body of GET /me: the signed-in user. */
export class MeDto {
  @ApiProperty({
    description: 'FusionAuth user Id.',
    example: '00000000-0000-0000-0000-000000000001',
  })
  id: string

  @ApiProperty({ description: 'E-mail address.', nullable: true, type: String })
  email: string | null

  @ApiProperty({ description: 'Roles in the Lokkstep application.', example: ['user'] })
  roles: string[]
}

/** Body of every 401 answer (Nest's standard error JSON). */
export class UnauthorizedDto {
  @ApiProperty({ example: 401 })
  statusCode: number

  @ApiProperty({ example: 'Sign-in required: no access token was sent.' })
  message: string

  @ApiProperty({ example: 'Unauthorized' })
  error: string
}
