import { Card, Icon } from '@lokkstep/ui'
import { A, useLocation } from '@solidjs/router'

export default function NotFoundPage() {
  const location = useLocation()

  return (
    <section class="mx-auto max-w-xl px-4 py-10 sm:px-8">
      <Card class="space-y-4 text-center">
        <Icon name="search" size={24} class="mx-auto text-muted" />
        <div class="space-y-1">
          <h1 class="text-title font-semibold">Page not found</h1>
          <p class="text-body text-muted">
            Nothing lives at <code class="break-all text-text">{location.pathname}</code>.
          </p>
        </div>
        <A
          href="/"
          class="inline-flex rounded-small text-label text-action underline outline-none focus-visible:ring-2 focus-visible:ring-focus"
        >
          Back to home
        </A>
      </Card>
    </section>
  )
}
