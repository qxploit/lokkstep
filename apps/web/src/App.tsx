// Root screen of Lokkstep. For now it only shows whether the API answers,
// which proves the whole chain (web app -> API -> database) works.
import { createResource, Show } from 'solid-js'

/** API base URL; set VITE_API_URL to point at another environment. */
const API_URL = import.meta.env.VITE_API_URL ?? 'http://localhost:8080'

type Health = { status: string; database: string }

/** Asks the API for its health through GraphQL. */
async function fetchHealth(): Promise<Health> {
  const res = await fetch(`${API_URL}/graphql`, {
    method: 'POST',
    headers: { 'content-type': 'application/json' },
    body: JSON.stringify({ query: '{ health { status database } }' }),
  })
  const body = await res.json()
  return body.data.health
}

export default function App() {
  const [health] = createResource(fetchHealth)

  return (
    <main class="min-h-screen bg-neutral-950 text-neutral-100 flex items-center justify-center">
      <div class="text-center space-y-3">
        <h1 class="text-4xl font-semibold tracking-tight">Lokkstep</h1>
        <Show
          when={!health.error}
          fallback={<p class="text-red-400">API unreachable at {API_URL}</p>}
        >
          <p class="text-neutral-400">
            API: {health()?.status ?? '...'} · database: {health()?.database ?? '...'}
          </p>
        </Show>
      </div>
    </main>
  )
}
