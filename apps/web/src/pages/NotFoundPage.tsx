// 404 page: shown for any path no route matches.
import { A, useLocation } from '@solidjs/router'

export default function NotFoundPage() {
  const location = useLocation()

  return (
    <section class="space-y-3">
      <h1 class="text-2xl font-semibold tracking-tight">Page not found</h1>
      <p class="text-sm text-neutral-400">
        Nothing lives at <code class="text-neutral-200">{location.pathname}</code>.
      </p>
      <A href="/" class="text-sm text-emerald-400 hover:text-emerald-300">
        Back to home
      </A>
    </section>
  )
}
