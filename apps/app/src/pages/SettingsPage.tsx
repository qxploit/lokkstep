import { Card, Icon } from '@lokkstep/ui'
import { A } from '@solidjs/router'

export default function SettingsPage() {
  return (
    <section class="mx-auto max-w-4xl space-y-6 px-4 py-6 sm:px-8 sm:py-8">
      <header class="space-y-1">
        <h1 class="text-title font-semibold">Settings</h1>
        <p class="text-body text-muted">Manage your Lokkstep account.</p>
      </header>
      <A
        href="/settings/billing"
        class="group block rounded-medium outline-none focus-visible:ring-2 focus-visible:ring-focus"
      >
        <Card class="flex items-start gap-3 group-hover:bg-raised">
          <Icon name="billing" size={20} class="mt-0.5 shrink-0 text-action" />
          <div>
            <h2 class="text-label font-semibold">Billing</h2>
            <p class="text-body text-muted">Plan, seats, payments and invoices.</p>
          </div>
        </Card>
      </A>
    </section>
  )
}
