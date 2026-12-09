// Root component of Lokkstep: mounts the app-wide providers, then the router.
//   urql Provider          -> GraphQL client for every component
//   QueryClientProvider    -> TanStack Query cache for non-GraphQL data
//   SessionGate            -> only signed-in users get past this point
//   Router (root=AppShell) -> sidebar layout around the current page
import { ToastProvider } from '@lokkstep/ui'
import { Route, Router } from '@solidjs/router'
import { QueryClientProvider } from '@tanstack/solid-query'
import { Provider as GraphqlProvider } from '@urql/solid'
import { lazy } from 'solid-js'
import { SessionGate } from './components/auth/SessionGate'
import { AppShell } from './components/layout/AppShell'
import { graphqlClient } from './graphql/client'
import { queryClient } from './lib/query-client'

// Pages are loaded on demand so the first screen downloads less code.
const HomePage = lazy(() => import('./pages/HomePage'))
const AssistantPage = lazy(() => import('./pages/AssistantPage'))
const SettingsPage = lazy(() => import('./pages/SettingsPage'))
const BillingPage = lazy(() => import('./pages/BillingPage'))
const InboxPage = lazy(() => import('./pages/InboxPage'))
const DesignPage = lazy(() => import('./pages/DesignPage'))
const NotFoundPage = lazy(() => import('./pages/NotFoundPage'))

export default function App() {
  return (
    <GraphqlProvider value={graphqlClient}>
      <QueryClientProvider client={queryClient}>
        <ToastProvider>
          <SessionGate>
            <Router root={AppShell}>
              <Route path="/" component={HomePage} />
              <Route path="/inbox" component={InboxPage} />
              <Route path="/design" component={DesignPage} />
              <Route path="/assistant" component={AssistantPage} />
              <Route path="/settings" component={SettingsPage} />
              <Route path="/settings/billing" component={BillingPage} />
              {/* Catch-all: any path not matched above. */}
              <Route path="*404" component={NotFoundPage} />
            </Router>
          </SessionGate>
        </ToastProvider>
      </QueryClientProvider>
    </GraphqlProvider>
  )
}
