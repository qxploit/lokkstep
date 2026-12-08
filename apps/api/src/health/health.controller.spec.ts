// Unit tests for HealthController. The core probe is replaced by a stub so
// the tests never make network calls.
import { ServiceUnavailableException } from '@nestjs/common'
import { Test } from '@nestjs/testing'
import { CoreHealthService } from './core-health.service.js'
import { HealthController } from './health.controller.js'
import type { CoreHealthDto } from './health.dto.js'

describe('HealthController', () => {
  let controller: HealthController
  const checkCore = vi.fn<() => Promise<CoreHealthDto>>()

  beforeEach(async () => {
    checkCore.mockReset()
    const moduleRef = await Test.createTestingModule({
      controllers: [HealthController],
      providers: [{ provide: CoreHealthService, useValue: { checkCore } }],
    }).compile()
    controller = moduleRef.get(HealthController)
  })

  it('reports the gateway itself as ok', () => {
    const health = controller.getGatewayHealth()
    expect(health.status).toBe('ok')
    expect(health.service).toBe('@lokkstep/api')
    expect(health.uptimeSeconds).toBeGreaterThanOrEqual(0)
    expect(Number.isNaN(Date.parse(health.timestamp))).toBe(false)
  })

  it('returns the core report when the core is up', async () => {
    const report: CoreHealthDto = {
      status: 'up',
      url: 'http://localhost:8080/ready',
      latencyMs: 5,
      httpStatus: 200,
      core: { ready: true },
    }
    checkCore.mockResolvedValue(report)
    await expect(controller.getCoreHealth()).resolves.toEqual(report)
  })

  it('answers 503 with the report when the core is unreachable', async () => {
    const report: CoreHealthDto = {
      status: 'unreachable',
      url: 'http://localhost:8080/ready',
      latencyMs: 1,
      error: 'fetch failed (ECONNREFUSED)',
    }
    checkCore.mockResolvedValue(report)
    const failure = await controller.getCoreHealth().catch((error: unknown) => error)
    expect(failure).toBeInstanceOf(ServiceUnavailableException)
    expect((failure as ServiceUnavailableException).getResponse()).toEqual(report)
  })
})
