// The single GraphQL client of the web app.
// Queries and mutations go over HTTP (fetchExchange); subscriptions go over a
// WebSocket using the graphql-ws protocol (subscriptionExchange). Components
// reach this client through the urql <Provider> mounted in App.tsx.
import { Client, cacheExchange, fetchExchange, subscriptionExchange } from '@urql/core'
import { createClient as createWebSocketClient } from 'graphql-ws'
import { GRAPHQL_HTTP_URL, GRAPHQL_WS_URL } from '../lib/api-config'

/**
 * WebSocket client for GraphQL subscriptions. graphql-ws is lazy by default:
 * no socket is opened until the first subscription starts, so this costs
 * nothing while the app uses no subscriptions.
 */
const subscriptionSocket = createWebSocketClient({ url: GRAPHQL_WS_URL })

/** urql client shared by the whole app. */
export const graphqlClient = new Client({
  url: GRAPHQL_HTTP_URL,
  // urql sends short queries as GET by default. The API answers GET /graphql
  // with the GraphiQL playground page, so every operation must be a POST.
  preferGetMethod: false,
  exchanges: [
    // Document cache: identical queries are served from memory.
    cacheExchange,
    // Route subscription operations to the WebSocket instead of HTTP.
    subscriptionExchange({
      forwardSubscription(request) {
        // graphql-ws requires a query string; urql may omit it for
        // persisted operations, so default to an empty one.
        const operation = { ...request, query: request.query ?? '' }
        return {
          subscribe(sink) {
            const unsubscribe = subscriptionSocket.subscribe(operation, sink)
            return { unsubscribe }
          },
        }
      },
    }),
    // Everything else (queries, mutations) goes over HTTP.
    fetchExchange,
  ],
})
