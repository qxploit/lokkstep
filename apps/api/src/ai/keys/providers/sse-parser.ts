// Minimal Server-Sent Events reader for provider streams (fetch body ->
// events), following the parsing rules of the HTML Living Standard:
// lines end with \n, \r\n or \r; a blank line dispatches the event; lines
// starting with ":" are comments (OpenRouter sends ": OPENROUTER
// PROCESSING" keep-alives); several `data:` lines are joined with \n.

/** One event as received: `event` is null when the server sent no event name. */
export type RawSseEvent = { event: string | null; data: string }

/** Reads SSE events from a byte stream until it ends. */
export async function* readSseEvents(
  body: AsyncIterable<Uint8Array> | ReadableStream<Uint8Array>,
): AsyncGenerator<RawSseEvent> {
  const decoder = new TextDecoder()
  let buffer = ''
  let eventName: string | null = null
  let dataLines: string[] = []

  /** Handles one complete line; returns an event when the line was blank. */
  const handleLine = (line: string): RawSseEvent | null => {
    if (line === '') {
      if (dataLines.length === 0) {
        eventName = null
        return null
      }
      const dispatched = { event: eventName, data: dataLines.join('\n') }
      eventName = null
      dataLines = []
      return dispatched
    }
    if (line.startsWith(':')) return null
    const colon = line.indexOf(':')
    const field = colon === -1 ? line : line.slice(0, colon)
    let value = colon === -1 ? '' : line.slice(colon + 1)
    if (value.startsWith(' ')) value = value.slice(1)
    if (field === 'event') eventName = value
    else if (field === 'data') dataLines.push(value)
    // `id` and `retry` are not needed for one-shot provider streams.
    return null
  }

  for await (const chunk of body as AsyncIterable<Uint8Array>) {
    buffer += decoder.decode(chunk, { stream: true })
    // Split on any line ending; keep the last, possibly incomplete, piece.
    // A lone trailing \r may be the first half of \r\n: wait for more bytes.
    const lines = buffer.split(/\r\n|\n|\r(?!$)/)
    buffer = lines.pop() ?? ''
    for (const line of lines) {
      const event = handleLine(line)
      if (event) yield event
    }
  }
  buffer += decoder.decode()
  for (const line of buffer.split(/\r\n|\n|\r/)) {
    const event = handleLine(line)
    if (event) yield event
  }
  // A stream that ends without a final blank line still delivers its last event.
  const last = handleLine('')
  if (last) yield last
}
