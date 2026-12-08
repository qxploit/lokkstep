// AppShell: the frame around every page. A fixed sidebar with the app name
// and navigation on the left, the current page on the right. Used as the
// router's root layout, so it renders once and only `children` change.
// The bottom of the sidebar shows who is signed in and a sign-out button.
import { A } from '@solidjs/router'
import { For, type ParentProps } from 'solid-js'
import { SIGN_OUT_URL } from '../../lib/auth-config'
import { useSignedInUser } from '../auth/SessionGate'
import { Button } from '../ui/Button'

/** One entry of the sidebar navigation. */
type NavigationLink = {
  href: string
  label: string
  /** True when only the exact path should mark the link active ("/" would match everything otherwise). */
  exact?: boolean
}

const navigationLinks: NavigationLink[] = [
  { href: '/', label: 'Home', exact: true },
  { href: '/assistant', label: 'Assistant' },
  // Exact, so Settings is not highlighted together with Billing (/settings/billing).
  { href: '/settings', label: 'Settings', exact: true },
  { href: '/settings/billing', label: 'Billing' },
]

export function AppShell(props: ParentProps) {
  const user = useSignedInUser()

  return (
    <div class="flex min-h-screen bg-neutral-950 text-neutral-100">
      <aside class="flex w-56 shrink-0 flex-col border-r border-neutral-800 bg-neutral-900/60">
        <div class="px-5 py-5 text-lg font-semibold tracking-tight">Lokkstep</div>
        <nav class="flex flex-col gap-1 px-3" aria-label="Main">
          <For each={navigationLinks}>
            {(link) => (
              <A
                href={link.href}
                end={link.exact}
                class="rounded-md px-3 py-2 text-sm transition-colors"
                activeClass="bg-neutral-800 text-neutral-100"
                inactiveClass="text-neutral-400 hover:bg-neutral-800/60 hover:text-neutral-100"
              >
                {link.label}
              </A>
            )}
          </For>
        </nav>
        <div class="mt-auto space-y-2 border-t border-neutral-800 px-5 py-4">
          <p class="truncate text-xs text-neutral-400" title={user().email ?? undefined}>
            {user().email ?? 'Signed in'}
          </p>
          {/*
            A real form POST to the authentication front: it clears the
            httpOnly cookies (which this app cannot touch) and ends the
            FusionAuth session, then lands on the sign-in page.
          */}
          <form action={SIGN_OUT_URL} method="post">
            <Button type="submit" variant="ghost" class="w-full justify-start">
              Sign out
            </Button>
          </form>
        </div>
      </aside>
      <main class="flex-1 overflow-y-auto px-8 py-8">{props.children}</main>
    </div>
  )
}
