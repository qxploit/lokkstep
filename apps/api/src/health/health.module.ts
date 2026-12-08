// Health feature: liveness of the gateway and readiness of the Rust core.
import { Module } from '@nestjs/common'
import { CoreHealthService } from './core-health.service.js'
import { HealthController } from './health.controller.js'

@Module({
  controllers: [HealthController],
  providers: [CoreHealthService],
})
export class HealthModule {}
