// Typed application settings read from the environment.
//
// registerAs() puts them under the "app" namespace so they can be injected
// with @Inject(appConfig.KEY) and typed through ConfigType<typeof appConfig>,
// instead of reading loose strings with ConfigService.get().
import { registerAs } from '@nestjs/config'

/** Default port of the gateway; 3001 to 3003 are taken by other services. */
const DEFAULT_PORT = 3000
/** Default URL of the Rust core API when running everything locally. */
const DEFAULT_CORE_API_URL = 'http://localhost:8080'

/** Parses PORT, refusing anything that is not a valid TCP port number. */
function parsePort(rawPort: string | undefined): number {
  if (rawPort === undefined || rawPort.trim() === '') return DEFAULT_PORT
  const port = Number(rawPort)
  if (!Number.isInteger(port) || port < 1 || port > 65_535) {
    throw new Error(`PORT must be an integer between 1 and 65535, got "${rawPort}"`)
  }
  return port
}

/** Parses CORE_API_URL and strips trailing slashes so paths can be appended. */
function parseCoreApiUrl(rawUrl: string | undefined): string {
  const value = rawUrl?.trim() || DEFAULT_CORE_API_URL
  // new URL() throws on malformed values, failing fast at startup.
  return new URL(value).toString().replace(/\/+$/, '')
}

/** Parses CORS_ORIGINS ("a,b,c") into a list; empty means "allow any". */
function parseCorsOrigins(rawOrigins: string | undefined): string[] {
  return (rawOrigins ?? '')
    .split(',')
    .map((origin) => origin.trim())
    .filter((origin) => origin.length > 0)
}

export const appConfig = registerAs('app', () => ({
  port: parsePort(process.env.PORT),
  coreApiUrl: parseCoreApiUrl(process.env.CORE_API_URL),
  corsOrigins: parseCorsOrigins(process.env.CORS_ORIGINS),
}))

/** Shape of the "app" settings, for constructor injection. */
export type AppConfig = ReturnType<typeof appConfig>
