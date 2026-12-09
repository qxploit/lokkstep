import tokenStyles from '@lokkstep/tokens/tokens.css?raw'
import {
  Avatar,
  Badge,
  Button,
  Card,
  Checkbox,
  CommandPalette,
  Dialog,
  DropdownMenu,
  EmptyState,
  Icon,
  IconButton,
  IconRail,
  Input,
  iconNames,
  Kbd,
  ListRow,
  Popover,
  RadioGroup,
  SectionPanel,
  SegmentedControl,
  Select,
  Skeleton,
  Spinner,
  Switch,
  Tabs,
  TagChip,
  Textarea,
  ToastProvider,
  Tooltip,
  useToast,
} from '@lokkstep/ui'
import { createSignal, For, type JSX, type ParentProps } from 'solid-js'

type Theme = 'dark' | 'light'
type Tone = 'neutral' | 'action' | 'success' | 'warning' | 'danger' | 'info'

const tones: Tone[] = ['neutral', 'action', 'success', 'warning', 'danger', 'info']
const views = [
  { value: 'personal', label: 'Personal' },
  { value: 'team', label: 'Team' },
]

function variablesFor(selector: string) {
  const start = tokenStyles.indexOf(`${selector} {`)
  if (start < 0) return []
  const block = tokenStyles.slice(start, tokenStyles.indexOf('}', start))
  return Array.from(block.matchAll(/(--lk-[\w-]+):\s*([^;]+);/g), ([, key, value]) => [key, value])
}

// The shared CSS puts the dark palette on :root. Reapply only the theme-specific
// variables in this preview so the dark samples work inside the light app.
const lightKeys = new Set(variablesFor('[data-theme="light"]').map(([key]) => key))
const darkPreview = {
  ...Object.fromEntries(variablesFor(':root').filter(([key]) => lightKeys.has(key))),
  'color-scheme': 'dark',
} satisfies JSX.CSSProperties

function Example(props: ParentProps<{ title: string }>) {
  return (
    <section class="grid gap-3 border-t border-neutral-5 p-4 sm:p-5">
      <h3 class="text-label font-semibold">{props.title}</h3>
      {props.children}
    </section>
  )
}

function ToastExample() {
  const toast = useToast()
  return (
    <Button
      variant="secondary"
      onClick={() => toast('Sample saved', 'The preview is ready to review.')}
    >
      Show toast
    </Button>
  )
}

function ThemeGallery(props: { theme: Theme }) {
  const [mount, setMount] = createSignal<HTMLDivElement>()
  const [view, setView] = createSignal('personal')
  const [paletteOpen, setPaletteOpen] = createSignal(false)
  const [notice, setNotice] = createSignal('')
  const [selectedCommand, setSelectedCommand] = createSignal('')
  const [project, setProject] = createSignal('Studio')

  return (
    <article
      data-theme={props.theme}
      style={props.theme === 'dark' ? darkPreview : undefined}
      class="min-w-0 rounded-large border border-neutral-5 bg-canvas text-text"
    >
      <header class="px-4 py-5 sm:px-5">
        <h2 class="text-heading font-semibold">
          {props.theme === 'dark' ? 'Dark theme' : 'Light theme'}
        </h2>
      </header>
      <div ref={setMount} />
      <ToastProvider mount={mount()}>
        <Example title="Button and IconButton">
          <div class="flex flex-wrap items-center gap-2">
            <Button variant="primary">Primary</Button>
            <Button variant="secondary">Secondary</Button>
            <Button variant="ghost">Ghost</Button>
            <Button variant="danger">Danger</Button>
            <Button disabled>Disabled</Button>
            <IconButton label="Search">
              <Icon name="search" size={16} />
            </IconButton>
          </div>
        </Example>

        <Example title="Input, Textarea and Select">
          <Input label="Workspace name" placeholder="Studio" />
          <Input
            label="Workspace handle"
            value="Studio Space"
            error="Use lowercase letters and hyphens."
          />
          <Textarea label="Description" rows={2} placeholder="What is this workspace for?" />
          <Select
            label="Workspace"
            options={['Studio', 'Operations', 'Training']}
            value={project()}
            onChange={setProject}
            mount={mount()}
          />
        </Example>

        <Example title="Checkbox, Switch and RadioGroup">
          <Checkbox label="Include archived messages" />
          <Switch label="Desktop notifications" />
          <RadioGroup label="Workspace view" options={views} value={view()} onChange={setView} />
        </Example>

        <Example title="Dialog, Popover, Tooltip and DropdownMenu">
          <div class="flex flex-wrap items-center gap-2">
            <Dialog
              title="Workspace details"
              description="A modal dialog example."
              trigger="Open dialog"
              mount={mount()}
            >
              <p class="text-body">Press Escape or select Close to return to the gallery.</p>
            </Dialog>
            <Popover title="Workspace visibility" trigger="Open popover" mount={mount()}>
              <p class="text-body">Only invited members can open this workspace.</p>
            </Popover>
            <Tooltip
              label="Keyboard hint"
              content="Use Ctrl or Cmd + K to open commands."
              mount={mount()}
            >
              <Icon name="command" size={16} />
            </Tooltip>
            <DropdownMenu
              trigger="Choose workspace"
              mount={mount()}
              items={[
                { label: 'Studio', onSelect: () => setNotice('Studio selected') },
                { label: 'Operations', onSelect: () => setNotice('Operations selected') },
                { label: 'Archive', disabled: true, onSelect: () => undefined },
              ]}
            />
          </div>
          <p role="status" class="text-caption text-muted">
            {notice()}
          </p>
        </Example>

        <Example title="Tabs and SegmentedControl">
          <Tabs
            label="Workspace activity"
            defaultValue="activity"
            options={[
              {
                value: 'activity',
                label: 'Activity',
                content: <p class="py-2 text-body">Recent workspace updates.</p>,
              },
              {
                value: 'members',
                label: 'Members',
                content: <p class="py-2 text-body">People with workspace access.</p>,
              },
            ]}
          />
          <SegmentedControl
            label="Workspace view"
            options={views}
            value={view()}
            onChange={setView}
          />
        </Example>

        <Example title="Badge, TagChip, Avatar and Kbd">
          <div class="flex flex-wrap items-center gap-2">
            <For each={tones}>{(tone) => <Badge tone={tone}>{tone}</Badge>}</For>
          </div>
          <div class="flex flex-wrap items-center gap-2">
            <For each={tones}>{(tone) => <TagChip tone={tone}>{tone}</TagChip>}</For>
          </div>
          <div class="flex items-center gap-3">
            <Avatar name="Studio workspace" />
            <span class="text-caption">
              Open commands <Kbd>Ctrl</Kbd> + <Kbd>K</Kbd>
            </span>
          </div>
        </Example>

        <Example title="Card, Skeleton, Spinner and Toast">
          <Card class="space-y-3 p-4">
            <p class="text-body font-medium">Workspace activity</p>
            <div aria-hidden="true" class="grid gap-2">
              <Skeleton class="h-3 w-3/4" />
              <Skeleton class="h-3 w-1/2" />
            </div>
            <Spinner label="Loading activity" />
          </Card>
          <div>
            <ToastExample />
          </div>
        </Example>

        <Example title="EmptyState and ListRow">
          <EmptyState
            title="No starred messages"
            description="Star a message to find it here."
            icon={<Icon name="email-inbox" />}
          />
          <div class="min-w-0 rounded-medium border border-neutral-5">
            <ListRow
              sender="Studio team"
              subject="Workspace is ready"
              preview="The first members can now sign in."
              tags={[{ label: 'Setup', tone: 'info' }]}
              time="10:30 AM"
              unread
            />
          </div>
        </Example>

        <Example title="CommandPalette">
          <div>
            <Button variant="secondary" onClick={() => setPaletteOpen(true)}>
              Open palette preview
            </Button>
          </div>
          <CommandPalette
            open={paletteOpen()}
            onOpenChange={setPaletteOpen}
            mount={mount()}
            hotkey={false}
            commands={[
              {
                id: 'activity',
                label: 'View activity',
                group: 'Workspace',
                keywords: ['recent'],
                action: () => setSelectedCommand('Activity selected'),
              },
              {
                id: 'member',
                label: 'Invite member',
                group: 'Workspace',
                keywords: ['add'],
                action: () => setSelectedCommand('Invite selected'),
              },
              {
                id: 'search',
                label: 'Find message',
                group: 'Inbox',
                keywords: ['search'],
                action: () => setSelectedCommand('Find message selected'),
              },
            ]}
          />
          <p role="status" class="text-caption text-muted">
            {selectedCommand()}
          </p>
        </Example>

        <Example title="IconRail and SectionPanel">
          <div class="flex min-h-46 overflow-hidden rounded-medium border border-neutral-5">
            <IconRail
              label={`${props.theme === 'dark' ? 'Dark' : 'Light'} navigation preview`}
              top={
                <IconButton label="Studio workspace">
                  <Icon name="workspace" size={16} />
                </IconButton>
              }
              bottom={<Avatar name="Studio workspace" />}
            >
              <IconButton label="Inbox">
                <Icon name="email-inbox" size={16} />
              </IconButton>
              <IconButton label="Calendar">
                <Icon name="calendar" size={16} />
              </IconButton>
            </IconRail>
            <SectionPanel
              title="Inbox"
              class="min-w-0 flex-1"
              action={
                <Button variant="primary" size="sm">
                  New
                </Button>
              }
            >
              <div class="space-y-2 px-3 text-label text-muted">
                <p>Favorites</p>
                <p>Drafts</p>
              </div>
            </SectionPanel>
          </div>
        </Example>

        <Example title="Keystone icons">
          <ul class="grid grid-cols-3 gap-2 sm:grid-cols-4">
            <For each={iconNames}>
              {(name) => (
                <li class="flex min-w-0 flex-col items-center gap-1 rounded-small bg-surface px-1 py-2 text-center">
                  <Icon name={name} size={20} />
                  <span class="break-all text-caption text-muted">{name}</span>
                </li>
              )}
            </For>
          </ul>
        </Example>
      </ToastProvider>
    </article>
  )
}

export function DesignPage() {
  return (
    <section class="space-y-6 p-4 sm:p-6" aria-labelledby="design-title">
      <header class="space-y-1">
        <h1 id="design-title" class="text-title font-semibold">
          Keystone components
        </h1>
        <p class="text-body text-muted">Interactive previews in dark and light.</p>
      </header>
      <div class="grid items-start gap-4 min-[1150px]:grid-cols-2">
        <ThemeGallery theme="dark" />
        <ThemeGallery theme="light" />
      </div>
    </section>
  )
}

export default DesignPage
