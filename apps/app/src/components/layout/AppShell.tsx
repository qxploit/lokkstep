import {
  Avatar,
  Button,
  CommandPalette,
  Icon,
  IconButton,
  IconRail,
  Popover,
  SectionPanel,
} from '@lokkstep/ui'
import { A, useLocation, useNavigate } from '@solidjs/router'
import { createSignal, For, type ParentProps, Show } from 'solid-js'
import { SIGN_OUT_URL } from '../../lib/auth-config'
import { setTheme, theme, themeOptions } from '../../lib/theme'
import { useSignedInUser } from '../auth/SessionGate'

const destinations = [
  { href: '/', label: 'Home', icon: 'home' },
  { href: '/inbox', label: 'Inbox', icon: 'email-inbox' },
  { href: '/assistant', label: 'Assistant', icon: 'assistant' },
  { href: '/settings', label: 'Settings', icon: 'settings' },
  { href: '/settings/billing', label: 'Billing', icon: 'billing' },
] as const

const mailFolders = [
  { key: 'inbox', label: 'Inbox', icon: 'email-inbox' },
  { key: 'favorites', label: 'Favorites', icon: 'badge' },
  { key: 'drafts', label: 'Drafts', icon: 'docs' },
  { key: 'sent', label: 'Sent', icon: 'email' },
  { key: 'archive', label: 'Archive', icon: 'storage' },
] as const

const railLink =
  'relative grid size-10 place-items-center rounded-medium text-muted transition-colors duration-90 hover:bg-raised hover:text-text aria-[current=page]:bg-raised aria-[current=page]:text-action'
const railTrigger =
  railLink +
  ' cursor-pointer focus-visible:outline-offset-1 focus-visible:outline-2 focus-visible:outline-focus'
const sectionLink =
  'flex min-h-9 items-center gap-2.5 rounded-medium px-2.5 text-label text-muted transition-colors duration-90 hover:bg-raised hover:text-text aria-[current=page]:bg-raised aria-[current=page]:text-text'
const themeLabels = { system: 'System', dark: 'Dark', light: 'Light' }

export function AppShell(props: ParentProps) {
  const user = useSignedInUser()
  const location = useLocation()
  const navigate = useNavigate()
  const [paletteOpen, setPaletteOpen] = createSignal(false)
  const [panelOpen, setPanelOpen] = createSignal(false)
  const [moreOpen, setMoreOpen] = createSignal(false)
  let signOutForm: HTMLFormElement | undefined

  const inInbox = () => location.pathname === '/inbox'
  const folder = () => new URLSearchParams(location.search).get('folder') || 'inbox'
  const sectionTitle = () =>
    inInbox()
      ? 'Mail'
      : (destinations.find((item) => item.href === location.pathname)?.label ?? 'Workspace')

  function go(href: string) {
    setPanelOpen(false)
    navigate(href)
  }

  function openPalette() {
    setPaletteOpen(true)
  }

  const commands = [
    ...destinations.map(({ href, label }) => ({
      id: href,
      label,
      group: 'Navigate',
      action: () => go(href),
    })),
    {
      id: 'new',
      label: 'New sample message',
      group: 'Actions',
      action: () => go('/inbox?compose=1'),
    },
    ...themeOptions.map((value) => ({
      id: value,
      label: `${themeLabels[value]} theme`,
      group: 'Appearance',
      action: () => setTheme(value),
    })),
    {
      id: 'sign-out',
      label: 'Sign out',
      group: 'Account',
      action: () => signOutForm?.requestSubmit(),
    },
  ]

  return (
    <div class="h-dvh overflow-hidden bg-canvas text-text">
      <a
        href="#main-content"
        class="sr-only z-50 rounded-small bg-action p-2 text-on-action focus:not-sr-only focus:absolute focus:top-2 focus:left-2"
      >
        Skip to content
      </a>
      <div class="flex h-full overflow-hidden border-border bg-canvas md:rounded-large md:border">
        <IconRail
          top={
            <Popover
              title="Workspaces"
              placement="right-start"
              triggerLabel="Workspaces"
              triggerClass={railTrigger}
              trigger={
                <span
                  aria-hidden="true"
                  class="size-[22px] bg-action mask-[url(/keystone-symbol.svg)] mask-contain mask-no-repeat"
                />
              }
            >
              <p class="text-body">Lokkstep workspace</p>
              <p class="mt-1 text-caption text-muted">Current workspace</p>
            </Popover>
          }
          bottom={
            <>
              <A href="/settings" class={railLink} aria-label="Settings" title="Settings">
                <Icon name="settings" size={20} />
              </A>
              <Popover
                title="Account"
                placement="right-end"
                triggerLabel="Account"
                triggerClass={railTrigger}
                trigger={<Avatar name={user().email ?? 'Account'} class="size-7" />}
              >
                <p class="max-w-56 truncate text-muted" title={user().email ?? undefined}>
                  {user().email ?? 'Signed in'}
                </p>
                <fieldset class="my-3 flex gap-1">
                  <legend class="mb-1.5 text-caption text-muted">Theme</legend>
                  <For each={themeOptions}>
                    {(value) => (
                      <Button
                        size="sm"
                        variant={theme() === value ? 'secondary' : 'ghost'}
                        aria-pressed={theme() === value}
                        onClick={() => setTheme(value)}
                      >
                        {themeLabels[value]}
                      </Button>
                    )}
                  </For>
                </fieldset>
                <Button variant="ghost" onClick={() => signOutForm?.requestSubmit()}>
                  <Icon name="logout" size={16} />
                  Sign out
                </Button>
              </Popover>
            </>
          }
        >
          <IconButton
            label="New sample message"
            title="New sample message"
            variant="primary"
            onClick={() => go('/inbox?compose=1')}
          >
            <Icon name="plus" size={20} />
          </IconButton>
          <IconButton label="Search" title="Search (Ctrl or Cmd + K)" onClick={openPalette}>
            <Icon name="search" size={20} />
          </IconButton>
          <A href="/" end class={railLink} aria-label="Home" title="Home">
            <Icon name="home" size={20} />
          </A>
          <A href="/inbox" class={railLink} aria-label="Inbox" title="Inbox">
            <Icon name="email-inbox" size={20} />
          </A>
          <For each={['chat', 'tasks', 'calendar'] as const}>
            {(name) => (
              <span
                class="grid size-10 place-items-center rounded-medium text-muted opacity-60"
                aria-label={`${name} unavailable`}
                role="img"
                title={`${name[0]?.toUpperCase()}${name.slice(1)} is unavailable`}
              >
                <Icon name={name} size={20} />
              </span>
            )}
          </For>
          <A href="/assistant" class={railLink} aria-label="Assistant" title="Assistant">
            <Icon name="assistant" size={20} />
          </A>
          <Popover
            title="More"
            placement="right-start"
            triggerLabel="More"
            triggerClass={railTrigger}
            trigger={<Icon name="more" size={20} />}
            open={moreOpen()}
            onOpenChange={setMoreOpen}
          >
            <A href="/settings/billing" class={sectionLink} onClick={() => setMoreOpen(false)}>
              <Icon name="billing" size={16} /> Billing
            </A>
          </Popover>
        </IconRail>

        <div class="relative flex min-w-0 flex-1">
          <div
            id="section-navigation"
            class="absolute inset-y-0 top-13 left-0 z-20 shrink-0 md:static md:h-full md:block"
            classList={{ hidden: !panelOpen() }}
          >
            <SectionPanel
              title={sectionTitle()}
              class="h-full"
              action={
                <Button
                  variant="primary"
                  class="w-full justify-start"
                  onClick={() => go('/inbox?compose=1')}
                >
                  <Icon name="plus" />
                  New
                </Button>
              }
            >
              <Show
                when={inInbox()}
                fallback={
                  <nav class="grid gap-1" aria-label="Workspace">
                    <For each={destinations}>
                      {(item) => (
                        <A
                          class={sectionLink}
                          href={item.href}
                          end
                          onClick={() => setPanelOpen(false)}
                        >
                          <Icon name={item.icon} size={16} />
                          {item.label}
                        </A>
                      )}
                    </For>
                  </nav>
                }
              >
                <nav class="grid gap-1" aria-label="Mail folders">
                  <For each={mailFolders}>
                    {(item) => (
                      <>
                        <Show when={item.key === 'archive'}>
                          <h3 class="mt-5 px-2.5 pb-1 text-caption text-muted">Library</h3>
                        </Show>
                        <a
                          class={sectionLink}
                          href={item.key === 'inbox' ? '/inbox' : `/inbox?folder=${item.key}`}
                          aria-current={folder() === item.key ? 'page' : undefined}
                          onClick={(event) => {
                            if (event.metaKey || event.ctrlKey || event.shiftKey || event.altKey)
                              return
                            event.preventDefault()
                            go(event.currentTarget.getAttribute('href') ?? '/inbox')
                          }}
                        >
                          <Icon name={item.icon} size={16} />
                          {item.label}
                        </a>
                      </>
                    )}
                  </For>
                </nav>
              </Show>
            </SectionPanel>
          </div>

          <div class="flex min-w-0 flex-1 flex-col">
            <div class="flex items-center gap-2 border-b border-border bg-surface p-2 md:hidden">
              <IconButton
                label="Section navigation"
                aria-controls="section-navigation"
                aria-expanded={panelOpen()}
                onClick={() => setPanelOpen((open) => !open)}
              >
                <Icon name="menu" />
              </IconButton>
              <span class="text-label">{sectionTitle()}</span>
            </div>
            <main id="main-content" tabIndex={-1} class="min-h-0 min-w-0 flex-1 overflow-auto">
              {props.children}
            </main>
          </div>
        </div>
      </div>
      {/* The auth front clears the HTTP-only cookies and ends the session. */}
      <form ref={signOutForm} action={SIGN_OUT_URL} method="post" />
      <CommandPalette open={paletteOpen()} onOpenChange={setPaletteOpen} commands={commands} />
    </div>
  )
}
