// Where the Lokkstep API lives. One place so every client (GraphQL over HTTP,
// GraphQL over WebSocket, plain fetches) talks to the same server.

/** API base URL, e.g. http://localhost:8080. Override with VITE_API_URL. */
export const API_BASE_URL: string = import.meta.env.VITE_API_URL ?? 'http://localhost:8080'

/** GraphQL endpoint for queries and mutations (HTTP POST). */
export const GRAPHQL_HTTP_URL = `${API_BASE_URL}/graphql`

/**
 * GraphQL endpoint for subscriptions (WebSocket). Same path as HTTP, with the
 * scheme swapped: http -> ws, https -> wss.
 */
export const GRAPHQL_WS_URL = GRAPHQL_HTTP_URL.replace(/^http/, 'ws')
