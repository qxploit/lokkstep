// Home page: shows whether the API and its database answer. This proves the
// whole chain (web app -> GraphQL API -> database) works end to end.
import { createQuery } from '@urql/solid'
import { Match, Switch } from 'solid-js'
import { Button } from '../components/ui/Button'
import { ApiHealthQuery } from '../graphql/queries/health'
import { API_BASE_URL } from '../lib/api-config'

export default function HomePage() {
  // Typed by codegen: healthResult.data?.health is { status, database }.
  const [healthResult, reloadHealth] = createQuery({ query: ApiHealthQuery })

  /** Bypasses the cache so the check really reaches the server again. */
  const checkAgain = () => reloadHealth({ requestPolicy: 'network-only' })

  return (
    <section class="max-w-xl space-y-6">
      <header class="space-y-1">
        <h1 class="text-2xl font-semibold tracking-tight">Home</h1>
        <p class="text-sm text-neutral-400">Status of the Lokkstep API.</p>
      </header>

      <div class="rounded-lg border border-neutral-800 bg-neutral-900 p-5">
        <Switch>
          <Match when={healthResult.fetching}>
            <p class="text-neutral-400">Checking the API...</p>
          </Match>
          <Match when={healthResult.error}>
            {(error) => (
              <div class="space-y-1">
                <p class="text-red-400">API unreachable at {API_BASE_URL}</p>
                {/* The underlying message tells a developer what actually failed. */}
                <p class="text-xs text-neutral-500">{error().message}</p>
              </div>
            )}
          </Match>
          <Match when={healthResult.data?.health}>
            {(health) => (
              <dl class="grid grid-cols-2 gap-y-2 text-sm">
                <dt class="text-neutral-400">API</dt>
                <dd>{health().status}</dd>
                <dt class="text-neutral-400">Database</dt>
                <dd>{health().database}</dd>
                <dt class="text-neutral-400">Redis</dt>
                <dd>{health().redis}</dd>
              </dl>
            )}
          </Match>
        </Switch>
      </div>

      <Button variant="secondary" onClick={checkAgain} disabled={healthResult.fetching}>
        Check again
      </Button>
    </section>
  )
}
