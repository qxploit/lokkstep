import { Button, Card, Icon, Spinner } from '@lokkstep/ui'
import { A } from '@solidjs/router'
import { createQuery } from '@urql/solid'
import { Match, Switch } from 'solid-js'
import { ApiHealthQuery } from '../graphql/queries/health'
import { API_BASE_URL } from '../lib/api-config'

export default function HomePage() {
  const [healthResult, reloadHealth] = createQuery({ query: ApiHealthQuery })

  /** Bypasses the cache so the check really reaches the server again. */
  const checkAgain = () => reloadHealth({ requestPolicy: 'network-only' })

  return (
    <section class="mx-auto max-w-4xl space-y-8 px-4 py-6 sm:px-8 sm:py-8">
      <header class="space-y-1">
        <h1 class="text-title font-semibold">Home</h1>
        <p class="text-body text-muted">Open a workspace tool or check the API connection.</p>
      </header>

      <nav class="grid gap-3 sm:grid-cols-2" aria-label="Workspace tools">
        <A
          href="/inbox"
          class="group rounded-medium outline-none focus-visible:ring-2 focus-visible:ring-focus"
        >
          <Card class="flex h-full items-start gap-3 group-hover:bg-raised">
            <Icon name="email-inbox" size={20} class="mt-0.5 shrink-0 text-action" />
            <div>
              <h2 class="text-label font-semibold">Inbox</h2>
              <p class="text-body text-muted">Explore the inbox with sample messages.</p>
            </div>
          </Card>
        </A>
        <A
          href="/assistant"
          class="group rounded-medium outline-none focus-visible:ring-2 focus-visible:ring-focus"
        >
          <Card class="flex h-full items-start gap-3 group-hover:bg-raised">
            <Icon name="assistant" size={20} class="mt-0.5 shrink-0 text-action" />
            <div>
              <h2 class="text-label font-semibold">Assistant</h2>
              <p class="text-body text-muted">Start a conversation with the assistant.</p>
            </div>
          </Card>
        </A>
      </nav>

      <Card>
        <div class="mb-4 flex flex-wrap items-center justify-between gap-3">
          <h2 class="text-heading font-semibold">API status</h2>
          <Button variant="secondary" onClick={checkAgain} disabled={healthResult.fetching}>
            Check again
          </Button>
        </div>
        <Switch>
          <Match when={healthResult.fetching}>
            <div class="flex items-center gap-2 text-body text-muted" role="status">
              <Spinner />
              <span>Checking the API...</span>
            </div>
          </Match>
          <Match when={healthResult.error}>
            {(error) => (
              <div class="space-y-1" role="alert">
                <p class="break-words text-body text-danger">API unreachable at {API_BASE_URL}</p>
                <p class="break-words text-caption text-muted">{error().message}</p>
              </div>
            )}
          </Match>
          <Match when={healthResult.data?.health}>
            {(health) => (
              <dl class="grid grid-cols-[minmax(5rem,1fr)_2fr] gap-y-2 border-t border-border pt-4 text-body">
                <dt class="text-muted">API</dt>
                <dd>{health().status}</dd>
                <dt class="text-muted">Database</dt>
                <dd>{health().database}</dd>
                <dt class="text-muted">Redis</dt>
                <dd>{health().redis}</dd>
              </dl>
            )}
          </Match>
        </Switch>
      </Card>
    </section>
  )
}
