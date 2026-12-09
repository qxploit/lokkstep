import { Image } from '@kobalte/core/image'
import { Skeleton as KobalteSkeleton } from '@kobalte/core/skeleton'
import type { JSX } from 'solid-js'
import { For, Show, splitProps } from 'solid-js'
import { focusRing, hoverMotion } from './styles'

const toneStyles = {
  action: { badge: 'bg-action/15 text-action', dot: 'bg-action' },
  success: { badge: 'bg-success/15 text-success', dot: 'bg-success' },
  warning: { badge: 'bg-warning/15 text-warning', dot: 'bg-warning' },
  danger: { badge: 'bg-danger/15 text-danger', dot: 'bg-danger' },
  info: { badge: 'bg-info/15 text-info', dot: 'bg-info' },
  neutral: { badge: 'bg-raised text-muted', dot: 'bg-muted' },
}

export type Tone = keyof typeof toneStyles
type ChipProps = { children: JSX.Element; tone?: Tone; class?: string }
const chip =
  'inline-flex min-w-0 shrink-0 items-center gap-1.5 whitespace-nowrap rounded-full px-2 py-0.5 text-caption font-medium'

export function Badge(props: ChipProps) {
  return (
    <span class={[chip, toneStyles[props.tone ?? 'neutral'].badge, props.class].join(' ')}>
      {props.children}
    </span>
  )
}

export function TagChip(props: ChipProps) {
  return (
    <span
      class={[chip, 'max-w-full border border-border bg-surface text-muted', props.class].join(' ')}
    >
      <span
        aria-hidden="true"
        class={['size-1.5 shrink-0 rounded-full', toneStyles[props.tone ?? 'neutral'].dot].join(
          ' ',
        )}
      />
      <span class="truncate">{props.children}</span>
    </span>
  )
}

export function Avatar(props: {
  name: string
  src?: string
  class?: string
  decorative?: boolean
}) {
  const initials = () =>
    props.name
      .trim()
      .split(/\s+/)
      .slice(0, 2)
      .map((part) => Array.from(part)[0])
      .join('')
      .toUpperCase()
  return (
    <Image
      as="span"
      role={props.decorative ? undefined : 'img'}
      aria-label={props.decorative ? undefined : props.name}
      aria-hidden={props.decorative || undefined}
      class={[
        'inline-flex size-8 shrink-0 items-center justify-center overflow-hidden rounded-full border border-border bg-raised text-caption font-semibold text-action',
        props.class,
      ].join(' ')}
    >
      <Show when={props.src}>
        {(src) => <Image.Img src={src()} alt="" class="size-full object-cover" />}
      </Show>
      <Image.Fallback aria-hidden="true">{initials() || '?'}</Image.Fallback>
    </Image>
  )
}

export function Card(props: JSX.HTMLAttributes<HTMLDivElement>) {
  const [style, native] = splitProps(props, ['class'])
  return (
    <div
      {...native}
      class={['rounded-large border border-border bg-surface p-4', style.class].join(' ')}
    />
  )
}

export function Skeleton(props: JSX.HTMLAttributes<HTMLDivElement>) {
  const [style, native] = splitProps(props, ['class'])
  return (
    <KobalteSkeleton
      {...native}
      aria-hidden="true"
      class={['h-4 rounded-small bg-raised motion-safe:animate-pulse', style.class].join(' ')}
    />
  )
}

export function Spinner(props: { label?: string; class?: string }) {
  return (
    <span
      role="status"
      class={['inline-flex items-center gap-2 text-label text-muted', props.class].join(' ')}
    >
      <span
        aria-hidden="true"
        class="size-4 rounded-full border-2 border-border border-t-action motion-safe:animate-spin"
      />
      <span class={props.label ? undefined : 'sr-only'}>{props.label ?? 'Loading'}</span>
    </span>
  )
}

export function Kbd(props: { children: JSX.Element; class?: string }) {
  return (
    <kbd
      class={[
        'inline-flex min-h-5 items-center rounded-small border border-border bg-canvas px-1.5 font-mono text-caption text-muted',
        props.class,
      ].join(' ')}
    >
      {props.children}
    </kbd>
  )
}

export function EmptyState(props: {
  title: string
  description?: JSX.Element
  icon?: JSX.Element
  action?: JSX.Element
  class?: string
}) {
  return (
    <div class={['grid justify-items-center gap-2 px-4 py-10 text-center', props.class].join(' ')}>
      <Show when={props.icon}>
        <span class="mb-1 grid size-10 place-items-center rounded-medium border border-border bg-raised text-action">
          {props.icon}
        </span>
      </Show>
      <h2 class="text-heading font-semibold">{props.title}</h2>
      <Show when={props.description}>
        <p class="max-w-sm text-body text-muted">{props.description}</p>
      </Show>
      <Show when={props.action}>
        <div class="mt-2">{props.action}</div>
      </Show>
    </div>
  )
}

type ListRowProps = {
  sender: string
  subject: string
  preview: string
  time: string
  dateTime?: string
  tags?: readonly { label: string; tone?: Tone }[]
  unread?: boolean
  onClick?: JSX.EventHandler<HTMLButtonElement, MouseEvent>
  class?: string
}

export function ListRow(props: ListRowProps) {
  // Fixed widths for the sender and time columns: every row is its own grid,
  // so flexible (fr) columns would size differently per row and the subjects
  // would not line up. Only the middle column flexes.
  const className = () =>
    [
      'grid min-h-12 w-full grid-cols-[0.5rem_6.5rem_minmax(0,1fr)_4.5rem] items-center gap-2 border-b border-neutral-5 px-3 py-2 text-left text-label sm:grid-cols-[0.5rem_8.5rem_minmax(0,1fr)_5rem] sm:gap-3 xl:grid-cols-[0.5rem_10rem_minmax(0,1fr)_5.5rem]',
      props.onClick &&
        [
          'rounded-small hover:bg-surface focus-visible:-outline-offset-2',
          focusRing,
          hoverMotion,
        ].join(' '),
      props.class,
    ]
      .filter(Boolean)
      .join(' ')
  const content = () => (
    <>
      <span
        aria-hidden="true"
        class={['size-1.5 rounded-full', props.unread ? 'bg-action' : 'bg-border'].join(' ')}
      />
      <span class={['truncate', props.unread ? 'font-semibold text-text' : 'text-muted'].join(' ')}>
        <Show when={props.unread}>
          <span class="sr-only">Unread. </span>
        </Show>
        {props.sender}
      </span>
      <span class="flex min-w-0 flex-wrap gap-x-2 gap-y-1 md:flex-nowrap md:items-center">
        <span class="flex min-w-0 grow flex-wrap items-baseline gap-x-2 md:flex-nowrap">
          <strong class="min-w-0 shrink-0 basis-full truncate font-semibold md:max-w-[55%] md:basis-auto">
            {props.subject}
          </strong>
          <span class="min-w-0 truncate text-muted">{props.preview}</span>
        </span>
        <Show when={props.tags?.length}>
          <span class="flex min-w-0 max-w-full shrink-0 flex-wrap gap-1 md:max-w-[48%]">
            <For each={props.tags}>{(tag) => <TagChip tone={tag.tone}>{tag.label}</TagChip>}</For>
          </span>
        </Show>
      </span>
      <time
        datetime={props.dateTime}
        class="justify-self-end text-right font-mono text-caption text-muted"
      >
        {props.time}
      </time>
    </>
  )
  return (
    <Show when={props.onClick} fallback={<div class={className()}>{content()}</div>}>
      <button type="button" class={className()} onClick={props.onClick}>
        {content()}
      </button>
    </Show>
  )
}

export function IconRail(props: {
  top?: JSX.Element
  bottom?: JSX.Element
  children: JSX.Element
  label?: string
  class?: string
}) {
  return (
    <nav
      aria-label={props.label ?? 'Workspace navigation'}
      class={[
        'flex min-h-0 w-14 shrink-0 flex-col items-center gap-2 border-r border-border bg-surface py-3',
        props.class,
      ].join(' ')}
    >
      <Show when={props.top}>
        <div class="flex shrink-0 flex-col items-center gap-1">{props.top}</div>
      </Show>
      <div class="flex min-h-0 w-full flex-1 flex-col items-center gap-1 overflow-y-auto py-1">
        {props.children}
      </div>
      <Show when={props.bottom}>
        <div class="mt-auto flex shrink-0 flex-col items-center gap-1">{props.bottom}</div>
      </Show>
    </nav>
  )
}

export function SectionPanel(props: {
  title: string
  action?: JSX.Element
  children: JSX.Element
  class?: string
}) {
  return (
    <aside
      aria-label={props.title}
      class={[
        'flex w-52 shrink-0 flex-col gap-4 overflow-y-auto border-r border-border bg-surface px-3 py-4',
        props.class,
      ].join(' ')}
    >
      <h2 class="px-2 text-heading font-semibold">{props.title}</h2>
      <Show when={props.action}>
        <div class="px-1">{props.action}</div>
      </Show>
      {props.children}
    </aside>
  )
}
