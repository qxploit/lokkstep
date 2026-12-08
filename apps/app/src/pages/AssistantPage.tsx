// Assistant page (/assistant): chat with the Lokkstep assistant.
//
// Replies stream in piece by piece from an AiProvider (today the gateway,
// see src/lib/ai/). The page keeps the conversation in memory only: it is
// not saved anywhere and is gone after a reload or "New chat".
//
// Keyboard: Enter sends, Shift+Enter adds a new line, Escape stops a reply.
// Special states: "AI not configured yet" when the gateway answers 503
// ai_not_configured, and "quota used up" when it answers 429.
import { A } from '@solidjs/router'
import { useQuery, useQueryClient } from '@tanstack/solid-query'
import {
  createEffect,
  createMemo,
  createSignal,
  For,
  Match,
  on,
  onCleanup,
  type ParentProps,
  Show,
  Switch,
} from 'solid-js'
import { createStore, produce } from 'solid-js/store'
import { Button } from '../components/ui/Button'
import {
  type AiChatMessage,
  type AiProvider,
  AiProviderError,
  type AiQuota,
} from '../lib/ai/ai-provider'
import { type AiMonthlyUsage, fetchAiUsage, ServerAiProvider } from '../lib/ai/server-ai-provider'

const USAGE_QUERY_KEY = ['ai', 'usage'] as const

/** The provider used for every reply until the hybrid router exists. */
const provider: AiProvider = new ServerAiProvider()

/** Human names of the plans, for the usage line. */
const PLAN_LABELS: Record<AiQuota['plan'], string> = {
  free: 'Free',
  pro: 'Pro',
  business: 'Business',
  max: 'Max',
}

type MessageStatus = 'streaming' | 'done' | 'stopped' | 'error'

/** One bubble of the conversation. */
type ChatEntry = {
  id: number
  role: 'user' | 'assistant'
  content: string
  status: MessageStatus
  /** True while the model thinks and no text has arrived yet. */
  thinking: boolean
  /** Why the reply failed, shown under it. */
  errorMessage: string | null
  /** The model declined to answer (stop reason "refusal"). */
  refused: boolean
}

/** Page-level problems that disable the composer. */
type BlockingState =
  | { kind: 'none' }
  | { kind: 'not_configured' }
  | { kind: 'quota_exhausted'; message: string; resetsAt: string | null }

const numberFormat = new Intl.NumberFormat('en-US')

/** Formats an ISO date as e.g. "Jan 1, 2027" (UTC, as quotas reset in UTC). */
function formatResetDate(isoDate: string): string {
  return new Date(isoDate).toLocaleDateString('en-US', {
    year: 'numeric',
    month: 'short',
    day: 'numeric',
    timeZone: 'UTC',
  })
}

/** Bordered panel, same look as the other pages. */
function Panel(props: ParentProps<{ class?: string }>) {
  return (
    <div class={`rounded-lg border border-neutral-800 bg-neutral-900 p-5 ${props.class ?? ''}`}>
      {props.children}
    </div>
  )
}

/** "12,345 of 50,000 tokens used this month" with a bar. */
function UsageIndicator(props: { usage: AiQuota }) {
  const percentUsed = () =>
    props.usage.quotaTokens > 0
      ? Math.min(100, Math.round((props.usage.usedTokens / props.usage.quotaTokens) * 100))
      : 100
  const barColor = () =>
    percentUsed() >= 100 ? 'bg-red-500' : percentUsed() >= 80 ? 'bg-amber-400' : 'bg-emerald-500'

  return (
    <div class="w-64 space-y-1.5 text-right">
      <p class="text-xs text-neutral-400">
        {PLAN_LABELS[props.usage.plan]} plan: {numberFormat.format(props.usage.usedTokens)} of{' '}
        {numberFormat.format(props.usage.quotaTokens)} tokens
      </p>
      <div
        class="h-1.5 overflow-hidden rounded-full bg-neutral-800"
        role="progressbar"
        aria-label="Assistant tokens used this month"
        aria-valuemin={0}
        aria-valuemax={100}
        aria-valuenow={percentUsed()}
      >
        <div class={`h-full ${barColor()} transition-all`} style={{ width: `${percentUsed()}%` }} />
      </div>
      <p class="text-xs text-neutral-500">Resets {formatResetDate(props.usage.resetsAt)}</p>
    </div>
  )
}

/** One message bubble. Text is rendered as plain text, never as HTML. */
function MessageBubble(props: { entry: ChatEntry }) {
  const isUser = () => props.entry.role === 'user'
  return (
    <div class={`flex ${isUser() ? 'justify-end' : 'justify-start'}`}>
      <div
        class={`max-w-[80%] rounded-lg px-4 py-3 text-sm leading-relaxed ${
          isUser()
            ? 'bg-emerald-500/15 text-neutral-100 ring-1 ring-emerald-500/30'
            : 'bg-neutral-900 text-neutral-100 ring-1 ring-neutral-800'
        }`}
      >
        <span class="sr-only">{isUser() ? 'You:' : 'Assistant:'}</span>
        <Show when={props.entry.thinking && props.entry.content === ''}>
          <span class="animate-pulse text-neutral-400">Thinking...</span>
        </Show>
        <p class="whitespace-pre-wrap break-words">{props.entry.content}</p>
        <Show when={props.entry.status === 'streaming' && !props.entry.thinking}>
          <span class="ml-0.5 inline-block h-4 w-1.5 animate-pulse bg-neutral-400 align-text-bottom" />
        </Show>
        <Show when={props.entry.status === 'stopped'}>
          <p class="mt-2 text-xs text-neutral-500">Stopped.</p>
        </Show>
        <Show when={props.entry.refused}>
          <p class="mt-2 text-xs text-amber-300">The assistant declined to answer this request.</p>
        </Show>
        <Show when={props.entry.errorMessage}>
          {(message) => <p class="mt-2 text-xs text-red-300">{message()}</p>}
        </Show>
      </div>
    </div>
  )
}

export default function AssistantPage() {
  const queryClient = useQueryClient()
  const usageQuery = useQuery(() => ({
    queryKey: USAGE_QUERY_KEY,
    queryFn: fetchAiUsage,
    // A missing configuration or quota answer will not change by retrying.
    retry: (failureCount, error) => !(error instanceof AiProviderError) && failureCount < 1,
  }))

  const [entries, setEntries] = createStore<ChatEntry[]>([])
  const [draft, setDraft] = createSignal('')
  const [tier, setTier] = createSignal<'default' | 'fast'>('default')
  const [isStreaming, setIsStreaming] = createSignal(false)
  const [blocking, setBlocking] = createSignal<BlockingState>({ kind: 'none' })
  let nextEntryId = 1
  let abortController: AbortController | null = null
  let messageList: HTMLDivElement | undefined
  let composer: HTMLTextAreaElement | undefined

  // The usage request tells early whether the assistant is set up at all.
  createEffect(() => {
    const error = usageQuery.error
    if (error instanceof AiProviderError && error.kind === 'not_configured') {
      setBlocking({ kind: 'not_configured' })
    }
  })
  createEffect(() => {
    const usage = usageQuery.data
    if (usage && usage.remainingTokens <= 0 && blocking().kind === 'none') {
      setBlocking({
        kind: 'quota_exhausted',
        message: 'You have used this month’s assistant quota for your plan.',
        resetsAt: usage.resetsAt,
      })
    }
  })

  // Keep the newest text in view while a reply streams, unless the user
  // scrolled up to read something earlier.
  createEffect(
    on(
      () => entries.map((entry) => entry.content.length).join(),
      () => {
        if (!messageList) return
        const distanceFromBottom =
          messageList.scrollHeight - messageList.scrollTop - messageList.clientHeight
        if (distanceFromBottom < 120) messageList.scrollTop = messageList.scrollHeight
      },
    ),
  )

  // Leaving the page stops a running reply (and its cost on the server).
  onCleanup(() => abortController?.abort())

  const canSend = createMemo(
    () => !isStreaming() && draft().trim().length > 0 && blocking().kind === 'none',
  )

  /** The conversation as the provider expects it: no empty or failed assistant turns. */
  function conversationForRequest(): AiChatMessage[] {
    return entries
      .filter((entry) => entry.content.trim() !== '' && entry.status !== 'error')
      .map((entry) => ({ role: entry.role, content: entry.content }))
  }

  function updateEntry(id: number, change: (entry: ChatEntry) => void) {
    setEntries(
      (entry) => entry.id === id,
      produce((entry) => change(entry)),
    )
  }

  async function send() {
    if (!canSend()) return
    const text = draft().trim()
    setDraft('')
    setEntries(entries.length, {
      id: nextEntryId++,
      role: 'user',
      content: text,
      status: 'done',
      thinking: false,
      errorMessage: null,
      refused: false,
    })
    const request = { messages: conversationForRequest(), tier: tier() }
    const replyId = nextEntryId++
    setEntries(entries.length, {
      id: replyId,
      role: 'assistant',
      content: '',
      status: 'streaming',
      thinking: false,
      errorMessage: null,
      refused: false,
    })

    abortController = new AbortController()
    setIsStreaming(true)
    try {
      const result = await provider.streamChat(
        request,
        {
          onThinking: () => updateEntry(replyId, (entry) => (entry.thinking = true)),
          onDelta: (piece) =>
            updateEntry(replyId, (entry) => {
              entry.thinking = false
              entry.content += piece
            }),
        },
        abortController.signal,
      )
      updateEntry(replyId, (entry) => {
        entry.status = 'done'
        entry.thinking = false
        entry.refused = result.stopReason === 'refusal'
        if (result.stopReason === 'max_tokens') {
          entry.errorMessage = 'The reply reached its maximum length and was cut off.'
        }
      })
      // The done event carries the updated quota: no need to refetch.
      if (result.quota) {
        const quota = result.quota
        queryClient.setQueryData<AiMonthlyUsage>(USAGE_QUERY_KEY, (previous) =>
          previous ? { ...previous, ...quota } : previous,
        )
      }
    } catch (error) {
      if (error instanceof DOMException && error.name === 'AbortError') {
        updateEntry(replyId, (entry) => {
          entry.status = 'stopped'
          entry.thinking = false
        })
        // Tokens used before stopping were still counted on the server.
        void queryClient.invalidateQueries({ queryKey: USAGE_QUERY_KEY })
      } else {
        handleFailure(replyId, error)
      }
    } finally {
      abortController = null
      setIsStreaming(false)
      composer?.focus()
    }
  }

  function handleFailure(replyId: number, error: unknown) {
    const providerError = error instanceof AiProviderError ? error : null
    if (providerError?.kind === 'not_configured') {
      setEntries((current) => current.filter((entry) => entry.id !== replyId))
      setBlocking({ kind: 'not_configured' })
      return
    }
    if (providerError?.kind === 'quota_exhausted') {
      setEntries((current) => current.filter((entry) => entry.id !== replyId))
      const resetsAt = providerError.details.resetsAt
      setBlocking({
        kind: 'quota_exhausted',
        message: providerError.message,
        resetsAt: typeof resetsAt === 'string' ? resetsAt : null,
      })
      void queryClient.invalidateQueries({ queryKey: USAGE_QUERY_KEY })
      return
    }
    updateEntry(replyId, (entry) => {
      entry.status = 'error'
      entry.thinking = false
      entry.errorMessage =
        providerError?.message ?? 'The assistant could not be reached. Check your connection.'
    })
  }

  function stop() {
    abortController?.abort()
  }

  function startNewChat() {
    stop()
    setEntries([])
    composer?.focus()
  }

  function handleComposerKeyDown(event: KeyboardEvent) {
    // isComposing: Enter also confirms IME input (Japanese, Chinese...);
    // that Enter must not send the message.
    if (event.key === 'Enter' && !event.shiftKey && !event.isComposing) {
      event.preventDefault()
      void send()
    } else if (event.key === 'Escape' && isStreaming()) {
      event.preventDefault()
      stop()
    }
  }

  return (
    <section class="mx-auto flex h-[calc(100vh-4rem)] max-w-4xl flex-col gap-4">
      <header class="flex items-start justify-between gap-6">
        <div class="space-y-1">
          <h1 class="text-2xl font-semibold tracking-tight">Assistant</h1>
          <p class="text-sm text-neutral-400">
            Ask anything. Conversations are not saved: they are cleared when you leave or start a
            new chat.
          </p>
        </div>
        <Show when={usageQuery.data}>{(usage) => <UsageIndicator usage={usage()} />}</Show>
      </header>

      <Switch>
        <Match when={blocking().kind === 'not_configured'}>
          <Panel>
            <h2 class="font-medium">AI not configured yet</h2>
            <p class="mt-1 text-sm text-neutral-400">
              The assistant is not set up on this server yet. Once it is, you can chat here.
            </p>
          </Panel>
        </Match>
        <Match when={blocking().kind !== 'not_configured'}>
          <div
            ref={messageList}
            class="flex-1 space-y-4 overflow-y-auto rounded-lg border border-neutral-800 bg-neutral-950 p-4"
            role="log"
            aria-label="Conversation"
          >
            <Show
              when={entries.length > 0}
              fallback={
                <p class="pt-10 text-center text-sm text-neutral-500">
                  Start the conversation below. Press Enter to send, Shift+Enter for a new line.
                </p>
              }
            >
              <For each={entries}>{(entry) => <MessageBubble entry={entry} />}</For>
            </Show>
          </div>

          <Show when={blocking().kind === 'quota_exhausted' ? blocking() : null}>
            {(state) => {
              const quotaState = state() as Extract<BlockingState, { kind: 'quota_exhausted' }>
              return (
                <Panel class="border-amber-700/60 bg-amber-950/30">
                  <h2 class="font-medium">Monthly quota used up</h2>
                  <p class="mt-1 text-sm text-neutral-300">
                    {quotaState.message}
                    <Show when={quotaState.resetsAt}>
                      {(resetsAt) => <> It resets on {formatResetDate(resetsAt())}.</>}
                    </Show>{' '}
                    <A href="/settings/billing" class="text-emerald-400 underline">
                      See plans
                    </A>
                  </p>
                </Panel>
              )
            }}
          </Show>

          <form
            class="space-y-2"
            onSubmit={(event) => {
              event.preventDefault()
              void send()
            }}
          >
            <label for="assistant-composer" class="sr-only">
              Message
            </label>
            <textarea
              id="assistant-composer"
              ref={composer}
              rows={3}
              value={draft()}
              onInput={(event) => setDraft(event.currentTarget.value)}
              onKeyDown={handleComposerKeyDown}
              disabled={blocking().kind !== 'none'}
              placeholder="Message the assistant"
              aria-describedby="assistant-composer-hint"
              class="w-full resize-none rounded-md border border-neutral-700 bg-neutral-900 px-3 py-2 text-sm text-neutral-100 outline-none placeholder:text-neutral-500 focus-visible:ring-2 focus-visible:ring-emerald-400/60 disabled:opacity-50"
            />
            <div class="flex items-center justify-between gap-3">
              <div class="flex items-center gap-3">
                <p id="assistant-composer-hint" class="text-xs text-neutral-500">
                  Enter to send, Shift+Enter for a new line
                  <Show when={isStreaming()}>, Escape to stop</Show>
                </p>
                <label class="flex items-center gap-2 text-xs text-neutral-400">
                  Model
                  <select
                    value={tier()}
                    onChange={(event) => setTier(event.currentTarget.value as 'default' | 'fast')}
                    disabled={isStreaming()}
                    class="rounded-md border border-neutral-700 bg-neutral-900 px-2 py-1 text-xs text-neutral-100 outline-none focus-visible:ring-2 focus-visible:ring-emerald-400/60"
                  >
                    <option value="default">Best quality</option>
                    <option value="fast">Faster</option>
                  </select>
                </label>
              </div>
              <div class="flex gap-2">
                <Button
                  type="button"
                  variant="ghost"
                  onClick={startNewChat}
                  disabled={entries.length === 0}
                >
                  New chat
                </Button>
                <Show
                  when={isStreaming()}
                  fallback={
                    <Button type="submit" disabled={!canSend()}>
                      Send
                    </Button>
                  }
                >
                  <Button type="button" variant="secondary" onClick={stop}>
                    Stop
                  </Button>
                </Show>
              </div>
            </div>
          </form>
        </Match>
      </Switch>
    </section>
  )
}
