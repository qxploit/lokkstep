// Adapts the Node/Express HTTP response to the ChatEventSink the chat
// service writes to. Only the few response members needed are typed here,
// so the gateway does not depend on Express type packages.
import type { ChatEventSink } from './ai-chat.service.js'

/** The parts of the HTTP response used to stream Server-Sent Events. */
export type StreamableResponse = {
  readonly writableEnded: boolean
  status(code: number): unknown
  setHeader(name: string, value: string): unknown
  flushHeaders(): void
  write(chunk: string): boolean
  end(): unknown
  on(event: 'close', listener: () => void): unknown
}

/** Formats one SSE event: an `event:` line, a `data:` line, a blank line. */
export function formatSseEvent(event: string, data: unknown): string {
  // JSON.stringify never emits raw newlines, so one data line is enough.
  return `event: ${event}\ndata: ${JSON.stringify(data)}\n\n`
}

export function createSseSink(response: StreamableResponse): ChatEventSink {
  return {
    open() {
      response.status(200)
      response.setHeader('Content-Type', 'text/event-stream; charset=utf-8')
      // No caching or transformation by proxies, and no buffering by nginx
      // (X-Accel-Buffering), so each delta reaches the browser at once.
      response.setHeader('Cache-Control', 'no-cache, no-transform')
      response.setHeader('Connection', 'keep-alive')
      response.setHeader('X-Accel-Buffering', 'no')
      response.flushHeaders()
    },
    send(event, data) {
      if (!response.writableEnded) response.write(formatSseEvent(event, data))
    },
    end() {
      if (!response.writableEnded) response.end()
    },
    onClientDisconnect(listener) {
      // 'close' also fires after a normal end(); only a close before the
      // response ended means the client went away.
      response.on('close', () => {
        if (!response.writableEnded) listener()
      })
    },
  }
}
