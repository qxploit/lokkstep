// Root module of the gateway: loads configuration once for the whole app
// and wires the feature modules.
import { Module } from '@nestjs/common'
import { ConfigModule } from '@nestjs/config'
import { appConfig } from './config/app.config.js'
import { HealthModule } from './health/health.module.js'

@Module({
  imports: [
    // isGlobal: every module can inject settings without re-importing.
    // cache: process.env is read once instead of on every lookup.
    ConfigModule.forRoot({ isGlobal: true, cache: true, load: [appConfig] }),
    HealthModule,
  ],
})
export class AppModule {}
