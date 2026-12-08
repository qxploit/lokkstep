// HTTP endpoints for health checks, used by load balancers, container
// orchestrators and the desktop/mobile clients to know what is available.
import { Controller, Get, ServiceUnavailableException } from '@nestjs/common'
import { ApiOkResponse, ApiServiceUnavailableResponse, ApiTags } from '@nestjs/swagger'
import { CoreHealthService } from './core-health.service.js'
import { CoreHealthDto, GatewayHealthDto } from './health.dto.js'

@ApiTags('health')
@Controller('health')
export class HealthController {
  constructor(private readonly coreHealth: CoreHealthService) {}

  /** GET /health: the gateway is up. Does not touch any dependency. */
  @Get()
  @ApiOkResponse({ type: GatewayHealthDto })
  getGatewayHealth(): GatewayHealthDto {
    return {
      status: 'ok',
      service: '@lokkstep/api',
      uptimeSeconds: Math.round(process.uptime()),
      timestamp: new Date().toISOString(),
    }
  }

  /**
   * GET /health/core: readiness of the Rust core behind the gateway.
   * Answers 200 when the core is ready and 503 (with the same report as
   * body) when it is not ready or cannot be reached.
   */
  @Get('core')
  @ApiOkResponse({ type: CoreHealthDto })
  @ApiServiceUnavailableResponse({ type: CoreHealthDto })
  async getCoreHealth(): Promise<CoreHealthDto> {
    const report = await this.coreHealth.checkCore()
    if (report.status !== 'up') throw new ServiceUnavailableException(report)
    return report
  }
}
