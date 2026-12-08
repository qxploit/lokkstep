// Probes the Rust core API (services/api) readiness endpoint.
import { Inject, Injectable } from '@nestjs/common'
import { type AppConfig, appConfig } from '../config/app.config.js'
import type { CoreHealthDto } from './health.dto.js'

/** Give up on the core after this many milliseconds. */
const CORE_PROBE_TIMEOUT_MS = 3_000

@Injectable()
export class CoreHealthService {
  constructor(@Inject(appConfig.KEY) private readonly config: AppConfig) {}

  /**
   * Calls GET {CORE_API_URL}/ready and reports what happened. It never
   * throws: a refused connection or timeout becomes status "unreachable",
   * so the gateway keeps serving even when the core is down.
   */
  async checkCore(): Promise<CoreHealthDto> {
    const url = `${this.config.coreApiUrl}/ready`
    const startedAt = performance.now()
    const elapsedMs = () => Math.round(performance.now() - startedAt)

    try {
      const response = await fetch(url, {
        headers: { Accept: 'application/json' },
        signal: AbortSignal.timeout(CORE_PROBE_TIMEOUT_MS),
      })
      // The core answers JSON ({ ready, database, redis }); tolerate anything else.
      const body: unknown = await response.json().catch(() => undefined)
      return {
        status: response.ok ? 'up' : 'down',
        url,
        latencyMs: elapsedMs(),
        httpStatus: response.status,
        core: body,
      }
    } catch (error) {
      return {
        status: 'unreachable',
        url,
        latencyMs: elapsedMs(),
        error: describeFetchError(error),
      }
    }
  }
}

/** Turns a fetch failure into a short, log-friendly reason. */
function describeFetchError(error: unknown): string {
  if (error instanceof DOMException && error.name === 'TimeoutError') {
    return `No answer within ${CORE_PROBE_TIMEOUT_MS} ms`
  }
  if (error instanceof Error) {
    // Node's fetch wraps the network error (ECONNREFUSED, ENOTFOUND...) in `cause`.
    const cause = error.cause as { code?: string } | undefined
    return cause?.code ? `${error.message} (${cause.code})` : error.message
  }
  return String(error)
}
