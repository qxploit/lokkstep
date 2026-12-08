// Minimal Server-Sent Events reader for fetch() responses.
//
// EventSource cannot send a POST body, so the chat request is a normal
// fetch and its body (a ReadableStream of bytes) is parsed here: events are
// separated by a blank line, each made of `event:` and `data:` lines.

/** One parsed SSE event. */
export type ServerSentEvent = {
  event: string
  data: string
}

/** Parses one raw event block ("event: x\ndata: {...}") into its fields. */
function parseEventBlock(block: string): ServerSentEvent | null {
  let event = 'message'
  const dataLines: string[] = []
  for (const line of block.split('\n')) {
    // Lines starting with ":" are comments (keep-alives).
    if (line === '' || line.startsWith(':')) continue
    const separator = line.indexOf(':')
    const field = separator === -1 ? line : line.slice(0, separator)
    // A single space after the colon is not part of the value.
    const value = separator === -1 ? '' : line.slice(separator + 1).replace(/^ /, '')
    if (field === 'event') event = value
    else if (field === 'data') dataLines.push(value)
  }
  return dataLines.length > 0 ? { event, data: dataLines.join('\n') } : null
}

/** Yields every event of an SSE response body, in order, until it ends. */
export async function* readServerSentEvents(
  body: ReadableStream<Uint8Array>,
): AsyncGenerator<ServerSentEvent> {
  const reader = body.getReader()
  const decoder = new TextDecoder()
  let buffer = ''
  try {
    while (true) {
      const { done, value } = await reader.read()
      if (done) break
      // stream: true keeps multi-byte characters split across chunks intact.
      buffer += decoder.decode(value, { stream: true }).replace(/\r\n?/g, '\n')
      let boundary = buffer.indexOf('\n\n')
      while (boundary !== -1) {
        const parsed = parseEventBlock(buffer.slice(0, boundary))
        buffer = buffer.slice(boundary + 2)
        if (parsed) yield parsed
        boundary = buffer.indexOf('\n\n')
      }
    }
    const last = parseEventBlock(buffer + decoder.decode())
    if (last) yield last
  } finally {
    reader.releaseLock()
  }
}
