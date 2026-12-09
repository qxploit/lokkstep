import { createMemo, createSignal, createUniqueId, For, onCleanup, onMount, Show } from 'solid-js'
import { Kbd } from './display'
import { Icon } from './icon'
import { Dialog } from './overlays'
import { fieldBase } from './styles'

export type Command = {
  id: string
  label: string
  group?: string
  keywords?: string | readonly string[]
  action: () => void
}

function matchScore(text: string, query: string) {
  const exact = text.indexOf(query)
  if (exact >= 0) return exact + (exact > 0 ? 4 : 0)

  // Score a subsequence by its start and gaps, so tight matches rank higher.
  let cursor = 0
  let gaps = 0
  for (const letter of query) {
    const index = text.indexOf(letter, cursor)
    if (index < 0) return Infinity
    gaps += index - cursor
    cursor = index + 1
  }
  return 30 + gaps
}

export function CommandPalette(props: {
  commands: readonly Command[]
  open: boolean
  onOpenChange: (open: boolean) => void
  mount?: Node
  hotkey?: boolean
}) {
  const [query, setQuery] = createSignal('')
  const [activeIndex, setActiveIndex] = createSignal(0)
  const resultsId = createUniqueId()
  const optionId = (index: number) => `${resultsId}-option-${index}`
  let searchInput: HTMLInputElement | undefined

  const groups = createMemo(() => {
    const terms = query().trim().toLowerCase().split(/\s+/).filter(Boolean)
    const ranked = props.commands
      .map((command) => {
        const keywords =
          typeof command.keywords === 'string'
            ? command.keywords
            : (command.keywords?.join(' ') ?? '')
        const label = command.label.toLowerCase()
        const searchText = [label, command.group ?? '', keywords].join(' ').toLowerCase()
        const score = terms.reduce(
          (total, term) =>
            total + Math.min(matchScore(label, term), matchScore(searchText, term) + 12),
          0,
        )
        return { command, score }
      })
      .filter(({ score }) => Number.isFinite(score))
      .sort((left, right) => left.score - right.score)

    const grouped = new Map<string, Command[]>()
    for (const { command } of ranked) {
      const group = command.group ?? 'Commands'
      const commands = grouped.get(group) ?? []
      commands.push(command)
      grouped.set(group, commands)
    }

    let index = 0
    return Array.from(grouped, ([label, commands]) => ({
      label,
      options: commands.map((command) => ({ command, index: index++ })),
    }))
  })
  const options = createMemo(() => groups().flatMap((group) => group.options))

  function reset() {
    setQuery('')
    setActiveIndex(0)
  }

  function activate(command: Command) {
    props.onOpenChange(false)
    command.action()
  }

  function navigateOptions(event: KeyboardEvent) {
    const entries = options()
    if (!entries.length || event.isComposing) return
    if (event.key === 'Enter') {
      event.preventDefault()
      const entry = entries[activeIndex()]
      if (entry) activate(entry.command)
      return
    }
    if (event.key !== 'ArrowDown' && event.key !== 'ArrowUp') return
    event.preventDefault()
    const next =
      (activeIndex() + (event.key === 'ArrowDown' ? 1 : -1) + entries.length) % entries.length
    setActiveIndex(next)
    document.getElementById(optionId(next))?.scrollIntoView({ block: 'nearest' })
  }

  onMount(() => {
    function handleShortcut(event: KeyboardEvent) {
      if (props.hotkey === false || event.defaultPrevented || event.isComposing || event.repeat)
        return
      if (
        !(event.ctrlKey || event.metaKey) ||
        event.altKey ||
        event.shiftKey ||
        event.key.toLowerCase() !== 'k'
      )
        return
      event.preventDefault()
      props.onOpenChange(!props.open)
    }

    document.addEventListener('keydown', handleShortcut)
    onCleanup(() => document.removeEventListener('keydown', handleShortcut))
  })

  return (
    <Dialog
      title="Command palette"
      open={props.open}
      onOpenChange={props.onOpenChange}
      mount={props.mount}
      onOpenAutoFocus={(event) => {
        reset()
        event.preventDefault()
        searchInput?.focus()
      }}
    >
      <div class="relative">
        <Icon
          name="search"
          size={17}
          class="pointer-events-none absolute top-1/2 left-3 -translate-y-1/2 text-muted"
        />
        <input
          ref={searchInput}
          type="search"
          role="combobox"
          autocomplete="off"
          aria-label="Search commands"
          aria-autocomplete="list"
          aria-expanded="true"
          aria-controls={resultsId}
          aria-activedescendant={options()[activeIndex()] ? optionId(activeIndex()) : undefined}
          placeholder="Search commands"
          class={[fieldBase, 'pl-9'].join(' ')}
          value={query()}
          onInput={(event) => {
            setQuery(event.currentTarget.value)
            setActiveIndex(0)
          }}
          onKeyDown={navigateOptions}
        />
      </div>
      <div
        id={resultsId}
        role="listbox"
        aria-label="Matching commands"
        class="mt-2 max-h-[min(40vh,20rem)] overflow-auto py-1"
      >
        <For each={groups()}>
          {(group) => (
            // biome-ignore lint/a11y/useSemanticElements: A listbox option group uses the ARIA group role without adding form semantics.
            <div role="group" aria-label={group.label} class="mb-2 last:mb-0">
              <div aria-hidden="true" class="px-2 py-1 text-caption font-medium text-muted">
                {group.label}
              </div>
              <For each={group.options}>
                {(entry) => (
                  <button
                    type="button"
                    id={optionId(entry.index)}
                    role="option"
                    tabIndex={-1}
                    aria-selected={activeIndex() === entry.index}
                    class="flex min-h-8 w-full cursor-default items-center justify-between gap-2 rounded-small px-2 py-1.5 text-left text-label aria-selected:bg-surface aria-selected:text-action"
                    onPointerMove={() => setActiveIndex(entry.index)}
                    onMouseDown={(event) => event.preventDefault()}
                    onClick={() => activate(entry.command)}
                  >
                    {entry.command.label}
                    <Show when={activeIndex() === entry.index}>
                      <Icon name="arrow-right" size={14} />
                    </Show>
                  </button>
                )}
              </For>
            </div>
          )}
        </For>
      </div>
      <Show when={!options().length}>
        <p role="status" class="px-2 py-5 text-center text-label text-muted">
          No matching commands.
        </p>
      </Show>
      <div
        aria-hidden="true"
        class="mt-2 flex flex-wrap items-center gap-1.5 border-t border-border pt-3 text-caption text-muted"
      >
        <Kbd>{'\u2191'}</Kbd>
        <Kbd>{'\u2193'}</Kbd> Navigate <Kbd>Enter</Kbd> Run <Kbd>Esc</Kbd> Close
      </div>
    </Dialog>
  )
}
