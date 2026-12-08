// Entry point of the Lokkstep API gateway (@lokkstep/api).
//
// The gateway is what desktop and mobile clients talk to; it sits in front
// of the Rust core (services/api). This file creates the Nest application
// and applies the cross-cutting settings: validation, CORS, OpenAPI docs.
import 'reflect-metadata'
import { Logger, ValidationPipe } from '@nestjs/common'
import { NestFactory } from '@nestjs/core'
import type { NestExpressApplication } from '@nestjs/platform-express'
import { DocumentBuilder, SwaggerModule } from '@nestjs/swagger'
import { AppModule } from './app.module.js'
import { type AppConfig, appConfig } from './config/app.config.js'

/** Builds, configures and starts the HTTP server. */
async function bootstrap(): Promise<void> {
  const app = await NestFactory.create<NestExpressApplication>(AppModule)
  const config = app.get<AppConfig>(appConfig.KEY)

  // Validate every incoming DTO: strip unknown properties, reject requests
  // that send them, and convert payloads to the declared DTO classes.
  app.useGlobalPipes(
    new ValidationPipe({
      whitelist: true,
      forbidNonWhitelisted: true,
      transform: true,
    }),
  )

  // Desktop (Tauri) and web clients call from other origins. An explicit
  // list is used when CORS_ORIGINS is set; otherwise any origin is allowed,
  // which is only acceptable for local development.
  app.enableCors({
    origin: config.corsOrigins.length > 0 ? config.corsOrigins : true,
    credentials: true,
  })

  // OpenAPI document generated from the controllers, served at /docs
  // (JSON at /docs-json).
  const openApiConfig = new DocumentBuilder()
    .setTitle('Lokkstep API gateway')
    .setDescription(
      'Gateway for Lokkstep desktop and mobile clients, in front of the Rust core API.',
    )
    .setVersion('0.0.0')
    .build()
  SwaggerModule.setup('docs', app, () => SwaggerModule.createDocument(app, openApiConfig))

  // Let Nest run shutdown hooks on SIGTERM / SIGINT (containers, Ctrl+C).
  app.enableShutdownHooks()

  await app.listen(config.port)
  Logger.log(`Listening on http://localhost:${config.port} (docs at /docs)`, 'Bootstrap')
}

await bootstrap()
