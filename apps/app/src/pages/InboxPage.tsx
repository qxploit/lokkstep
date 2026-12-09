import {
  Badge,
  Button,
  Dialog,
  DropdownMenu,
  EmptyState,
  Icon,
  Input,
  ListRow,
  SegmentedControl,
  TagChip,
  Textarea,
} from '@lokkstep/ui'
import { useSearchParams } from '@solidjs/router'
import { type ComponentProps, createMemo, createSignal, For, Show } from 'solid-js'
import { createStore } from 'solid-js/store'

type Message = Pick<
  ComponentProps<typeof ListRow>,
  'sender' | 'subject' | 'preview' | 'time' | 'tags' | 'unread'
> & {
  id: number
  folder?: 'drafts' | 'sent' | 'archive'
  favorite?: boolean
  channel?: 'noise'
}

const sampleMessages: Message[] = [
  {
    id: 1,
    sender: 'Platform team',
    subject: 'Review the staging cutover checklist',
    preview: 'The rollback rehearsal passed. Please confirm the remaining owners before Thursday.',
    time: '10:42 AM',
    tags: [{ label: 'Release', tone: 'action' }],
    unread: true,
    favorite: true,
  },
  {
    id: 2,
    sender: 'Studio team',
    subject: 'Workspace onboarding walkthrough',
    preview: 'The latest recording covers setup, invite permissions and first-run recovery.',
    time: '10:18 AM',
    tags: [{ label: 'Design', tone: 'info' }],
    unread: true,
  },
  {
    id: 3,
    sender: 'Finance desk',
    subject: 'December software renewals',
    preview: 'Three subscriptions renew next week. The revised totals are ready for review.',
    time: '9:56 AM',
    tags: [{ label: 'Finance', tone: 'success' }],
    unread: true,
  },
  {
    id: 4,
    sender: 'Security desk',
    subject: 'Confirm access for the support workspace',
    preview: 'Two temporary grants expire Friday. Reply with any extensions needed for the pilot.',
    time: '9:30 AM',
    tags: [{ label: 'Access', tone: 'warning' }],
    unread: true,
  },
  {
    id: 5,
    sender: 'Operations team',
    subject: 'Office hours moved to Thursday',
    preview: 'The new slot starts at 2 PM. Bring questions about workspace setup and migration.',
    time: '9:04 AM',
    tags: [{ label: 'Schedule', tone: 'info' }],
  },
  {
    id: 6,
    sender: 'Support desk',
    subject: 'Three open issues from the pilot',
    preview: 'The triage notes include reproduction details and an owner for each follow-up.',
    time: 'Yesterday',
    tags: [{ label: 'Support', tone: 'warning' }],
    favorite: true,
  },
  {
    id: 7,
    sender: 'Research team',
    subject: 'Notes from the first workspace cohort',
    preview: 'Participants found the invite flow quickly and asked for a clearer activity history.',
    time: 'Yesterday',
    tags: [{ label: 'Research', tone: 'info' }],
  },
  {
    id: 8,
    sender: 'Facilities desk',
    subject: 'Visitor badges for the training day',
    preview: 'The temporary badges will be at reception from 8 AM.',
    time: 'Yesterday',
    channel: 'noise',
    tags: [{ label: 'Operations', tone: 'neutral' }],
  },
  {
    id: 9,
    sender: 'Build reports',
    subject: 'Weekly dependency digest',
    preview: 'The workspace has six pending updates. The overnight checks completed successfully.',
    time: 'Yesterday',
    channel: 'noise',
    tags: [{ label: 'Automated', tone: 'neutral' }],
    unread: true,
  },
  {
    id: 10,
    sender: 'Training desk',
    subject: 'Recording available for last week’s demo',
    preview: 'The recording and transcript are both available in the training library.',
    time: 'Mon',
    channel: 'noise',
    tags: [{ label: 'Training', tone: 'info' }],
  },
  {
    id: 11,
    sender: 'You',
    subject: 'Pilot feedback summary',
    preview: 'The main requests from the cohort were easier navigation and clearer invite status.',
    time: 'Mon',
    folder: 'drafts',
    tags: [{ label: 'Draft', tone: 'neutral' }],
  },
  {
    id: 12,
    sender: 'You',
    subject: 'Release notes for the training workspace',
    preview: 'The sandbox now has separate permissions for trainers and participants.',
    time: 'Mon',
    folder: 'sent',
    tags: [{ label: 'Release', tone: 'action' }],
  },
  {
    id: 13,
    sender: 'Operations team',
    subject: 'October migration complete',
    preview: 'The old staging workspace was retired after the final validation run.',
    time: 'Oct 29',
    folder: 'archive',
    tags: [{ label: 'Release', tone: 'action' }],
  },
  {
    id: 14,
    sender: 'Data team',
    subject: 'Confirm the retention rule for exports',
    preview:
      'The proposed rule clears generated files after seven days and keeps the source records.',
    time: 'Yesterday',
    tags: [{ label: 'Policy', tone: 'warning' }],
  },
  {
    id: 15,
    sender: 'Studio team',
    subject: 'Navigation labels ready for review',
    preview: 'The glossary now matches the labels in the workspace switcher and command palette.',
    time: 'Mon',
    tags: [{ label: 'Design', tone: 'info' }],
  },
  {
    id: 16,
    sender: 'Finance desk',
    subject: 'Receipts reconciled for November',
    preview: 'The reconciliation is complete and the remaining receipts are in the shared folder.',
    time: 'Mon',
    tags: [{ label: 'Finance', tone: 'success' }],
  },
  {
    id: 17,
    sender: 'Platform team',
    subject: 'New integration credentials issued',
    preview:
      'The rotating keys are active in the sandbox. Confirm your production rotation window.',
    time: 'Fri',
    tags: [{ label: 'Access', tone: 'warning' }],
  },
  {
    id: 18,
    sender: 'Training desk',
    subject: 'Practice workspace ready for rehearsal',
    preview: 'The walkthrough uses seeded tickets, staged billing records and temporary groups.',
    time: 'Fri',
    tags: [{ label: 'Training', tone: 'info' }],
  },
]

const folders = {
  inbox: 'Inbox',
  favorites: 'Favorites',
  drafts: 'Drafts',
  sent: 'Sent',
  archive: 'Archive',
} as const

const timeLabels = {
  inbox: 'Received',
  favorites: 'Received',
  drafts: 'Updated',
  sent: 'Sent',
  archive: 'Archived',
}

export function InboxPage() {
  const [params, setParams] = useSearchParams<{ folder?: string; compose?: string }>()
  const [sample, setSample] = createStore({
    messages: sampleMessages.map((message) => ({ ...message })),
  })
  const [channel, setChannel] = createSignal('signal')
  const [query, setQuery] = createSignal('')
  const [unreadOnly, setUnreadOnly] = createSignal(false)
  const [selectedId, setSelectedId] = createSignal<number>()
  const [subject, setSubject] = createSignal('')
  const [body, setBody] = createSignal('')
  let nextDraftId = sampleMessages.length + 1
  let searchInput: HTMLInputElement | undefined
  let detailTrigger: HTMLButtonElement | undefined

  const folder = () => {
    const requested = params.folder ?? 'inbox'
    return Object.hasOwn(folders, requested) ? (requested as keyof typeof folders) : 'inbox'
  }
  const selected = createMemo(() => sample.messages.find((message) => message.id === selectedId()))
  const visible = createMemo(() => {
    const needle = query().trim().toLocaleLowerCase()
    return sample.messages.filter((message) => {
      const inFolder =
        folder() === 'favorites' ? message.favorite : (message.folder ?? 'inbox') === folder()
      return (
        inFolder &&
        (folder() !== 'inbox' || (message.channel ?? 'signal') === channel()) &&
        (!unreadOnly() || message.unread) &&
        [
          message.sender,
          message.subject,
          message.preview,
          ...(message.tags?.map((tag) => tag.label) ?? []),
        ].some((value) => value?.toLocaleLowerCase().includes(needle))
      )
    })
  })

  function updateMessage(id: number, changes: Partial<Message>) {
    setSample('messages', (message) => message.id === id, changes)
  }

  function saveDraft(event: SubmitEvent) {
    event.preventDefault()
    if (!subject().trim()) return

    setSample('messages', (current) => [
      {
        id: nextDraftId++,
        sender: 'You',
        subject: subject().trim(),
        preview: body().trim(),
        time: 'Now',
        folder: 'drafts',
        tags: [{ label: 'Draft', tone: 'neutral' }],
      },
      ...current,
    ])
    setSubject('')
    setBody('')
    setUnreadOnly(false)
    setQuery('')
    setParams({ folder: 'drafts', compose: undefined })
  }

  return (
    <section aria-labelledby="inbox-heading">
      <header class="border-b border-neutral-5 px-4 py-4 sm:px-6">
        <div class="flex items-center gap-2.5">
          <h1 id="inbox-heading" class="text-heading font-semibold">
            {folders[folder()]}
          </h1>
          <Badge tone="action">Sample data</Badge>
        </div>
        <p class="mt-1 text-caption text-muted">
          Fictional workspace messages. Changes reset when you leave this demo.
        </p>
      </header>

      <div class="flex flex-wrap items-center gap-2.5 border-b border-neutral-5 bg-surface px-4 py-2.5 sm:px-6">
        <Show when={folder() === 'inbox'}>
          <SegmentedControl
            label="Message category"
            value={channel()}
            onChange={setChannel}
            options={[
              { value: 'signal', label: 'Signal' },
              { value: 'noise', label: 'Noise' },
            ]}
          />
        </Show>
        <DropdownMenu
          trigger={
            <>
              <Icon name="filter" size={16} /> {unreadOnly() ? 'Unread only' : 'Filter'}
            </>
          }
          items={[
            { label: 'All messages', onSelect: () => setUnreadOnly(false) },
            { label: 'Unread only', onSelect: () => setUnreadOnly(true) },
          ]}
        />
        <Button variant="primary" size="sm" onClick={() => setParams({ compose: '1' })}>
          <Icon name="plus" size={16} /> New
        </Button>
        <div class="ml-auto flex w-full items-center gap-2 text-muted sm:w-52">
          <Icon name="search" size={16} />
          <Input
            ref={searchInput}
            type="search"
            aria-label="Search messages"
            placeholder="Search messages"
            value={query()}
            onInput={(event) => setQuery(event.currentTarget.value)}
          />
        </div>
      </div>

      <div class="flex justify-between border-b border-neutral-5 px-4 py-2 text-caption text-muted sm:px-6">
        <p role="status">
          {visible().length} {visible().length === 1 ? 'message' : 'messages'}
        </p>
        <span>{timeLabels[folder()]}</span>
      </div>
      <Show
        when={visible().length > 0}
        fallback={
          <EmptyState
            icon={<Icon name="email-inbox" />}
            title="No messages"
            description="Try another search or clear your filters."
            action={
              <Button
                variant="secondary"
                onClick={() => {
                  setQuery('')
                  setUnreadOnly(false)
                }}
              >
                Clear filters
              </Button>
            }
          />
        }
      >
        <ul aria-label={folders[folder()]}>
          <For each={visible()}>
            {(message) => (
              <li>
                <ListRow
                  sender={message.sender}
                  subject={message.subject}
                  preview={message.preview}
                  time={message.time}
                  unread={message.unread}
                  tags={message.tags}
                  onClick={(event) => {
                    detailTrigger = event.currentTarget
                    updateMessage(message.id, { unread: false })
                    setSelectedId(message.id)
                  }}
                />
              </li>
            )}
          </For>
        </ul>
      </Show>

      <Show when={selected()}>
        {(message) => (
          <Dialog
            title={message().subject}
            description={`${message().sender} · ${message().time} · Sample data`}
            open={true}
            onOpenChange={(open) => {
              if (!open) setSelectedId(undefined)
            }}
            onCloseAutoFocus={(event) => {
              event.preventDefault()
              // Marking a message read can remove its row from the unread view.
              const target = detailTrigger?.isConnected ? detailTrigger : searchInput
              target?.focus({ preventScroll: true })
            }}
          >
            <p class="text-body">{message().preview}</p>
            <div class="mt-4 flex flex-wrap gap-2">
              <For each={message().tags}>
                {(tag) => <TagChip tone={tag.tone}>{tag.label}</TagChip>}
              </For>
            </div>
            <Button
              class="mt-5"
              variant="secondary"
              onClick={() => updateMessage(message().id, { favorite: !message().favorite })}
            >
              {message().favorite ? 'Remove from favorites' : 'Add to favorites'}
            </Button>
          </Dialog>
        )}
      </Show>

      <Dialog
        title="New sample message"
        description="Save a draft in this demo inbox."
        open={params.compose === '1'}
        onOpenChange={(open) => setParams({ compose: open ? '1' : undefined })}
      >
        <form class="grid gap-4" onSubmit={saveDraft}>
          <Input
            required
            label="Subject"
            value={subject()}
            onInput={(event) => setSubject(event.currentTarget.value)}
          />
          <Textarea
            label="Message"
            rows={5}
            value={body()}
            onInput={(event) => setBody(event.currentTarget.value)}
          />
          <Button
            variant="primary"
            class="justify-self-end"
            type="submit"
            disabled={!subject().trim()}
          >
            Save draft
          </Button>
        </form>
      </Dialog>
    </section>
  )
}

export default InboxPage
