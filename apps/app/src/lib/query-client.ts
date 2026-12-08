// TanStack Query client for non-GraphQL async data (REST endpoints, Tauri
// commands, local files...). GraphQL data goes through urql instead, so the
// two caches never hold the same data.
import { QueryClient } from '@tanstack/solid-query'

export const queryClient = new QueryClient({
  defaultOptions: {
    queries: {
      // Data counts as fresh for 30 s: avoids refetching on every remount.
      staleTime: 30_000,
      // One retry is enough for a local-first app; repeated retries only
      // delay showing the error.
      retry: 1,
    },
  },
})
