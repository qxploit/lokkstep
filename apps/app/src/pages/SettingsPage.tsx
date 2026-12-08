// Settings page: entry point to the settings sections. Only Billing exists
// for now.
import { A } from '@solidjs/router'

export default function SettingsPage() {
  return (
    <section class="max-w-xl space-y-6">
      <header class="space-y-1">
        <h1 class="text-2xl font-semibold tracking-tight">Settings</h1>
        <p class="text-sm text-neutral-400">Manage your Lokkstep account.</p>
      </header>
      <A
        href="/settings/billing"
        class="block rounded-lg border border-neutral-800 bg-neutral-900 p-5 transition-colors hover:border-neutral-700"
      >
        <p class="font-medium">Billing</p>
        <p class="text-sm text-neutral-400">Plan, seats, payments and invoices.</p>
      </A>
    </section>
  )
}
