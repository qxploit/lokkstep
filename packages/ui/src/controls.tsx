import { Button as KobalteButton } from '@kobalte/core/button'
import type { Accessor, JSX } from 'solid-js'
import { createUniqueId, Show, splitProps } from 'solid-js'
import { buttonBase, fieldBase } from './styles'

const buttonVariants = {
  primary: 'bg-action text-on-action hover:bg-action/85',
  secondary: 'border border-border bg-surface text-text hover:bg-raised',
  ghost: 'text-muted hover:bg-raised hover:text-text',
  danger: 'border border-danger text-danger hover:bg-danger/10',
}

type ButtonProps = JSX.ButtonHTMLAttributes<HTMLButtonElement> & {
  variant?: keyof typeof buttonVariants
  size?: 'sm' | 'md'
}

export function Button(props: ButtonProps) {
  const [style, native] = splitProps(props, ['variant', 'size', 'class'])
  return (
    <KobalteButton
      type="button"
      {...native}
      class={[
        buttonBase,
        buttonVariants[style.variant ?? 'secondary'],
        style.size === 'sm' ? 'min-h-7 px-2.5' : 'min-h-9 px-3.5',
        style.class,
      ].join(' ')}
    />
  )
}

export function IconButton(props: ButtonProps & { label: string }) {
  const [style, native] = splitProps(props, ['label', 'variant', 'size', 'class'])
  return (
    <KobalteButton
      type="button"
      {...native}
      aria-label={style.label}
      title={native.title ?? style.label}
      class={[
        buttonBase,
        buttonVariants[style.variant ?? 'ghost'],
        style.size === 'sm' ? 'size-7' : 'size-9',
        style.class,
      ].join(' ')}
    />
  )
}

type FieldDetails = {
  id?: string
  label?: string
  description?: string
  error?: string
  children: (id: Accessor<string>, feedbackId: Accessor<string | undefined>) => JSX.Element
}

function FieldLayout(props: FieldDetails) {
  const generatedId = createUniqueId()
  const id = () => props.id ?? generatedId
  const feedbackId = () => (props.error || props.description ? `${id()}-feedback` : undefined)
  return (
    <div class="grid min-w-0 gap-1.5">
      <Show when={props.label}>
        <label for={id()} class="text-label font-medium">
          {props.label}
        </label>
      </Show>
      {props.children(id, feedbackId)}
      <Show when={props.error || props.description}>
        <p
          id={feedbackId()}
          class={props.error ? 'text-caption text-danger' : 'text-caption text-muted'}
        >
          {props.error || props.description}
        </p>
      </Show>
    </div>
  )
}

type InputDetails = Omit<FieldDetails, 'children' | 'id'>

// Keep native input events and refs so these controls work in existing forms.
export function Input(props: JSX.InputHTMLAttributes<HTMLInputElement> & InputDetails) {
  const [style, native] = splitProps(props, ['label', 'description', 'error', 'class', 'id'])
  return (
    <FieldLayout
      id={style.id}
      label={style.label}
      description={style.description}
      error={style.error}
    >
      {(id, feedbackId) => (
        <input
          {...native}
          id={id()}
          aria-invalid={style.error ? true : native['aria-invalid']}
          aria-describedby={
            [native['aria-describedby'], feedbackId()].filter(Boolean).join(' ') || undefined
          }
          class={[fieldBase, style.class].join(' ')}
        />
      )}
    </FieldLayout>
  )
}

export function Textarea(props: JSX.TextareaHTMLAttributes<HTMLTextAreaElement> & InputDetails) {
  const [style, native] = splitProps(props, ['label', 'description', 'error', 'class', 'id'])
  return (
    <FieldLayout
      id={style.id}
      label={style.label}
      description={style.description}
      error={style.error}
    >
      {(id, feedbackId) => (
        <textarea
          {...native}
          id={id()}
          aria-invalid={style.error ? true : native['aria-invalid']}
          aria-describedby={
            [native['aria-describedby'], feedbackId()].filter(Boolean).join(' ') || undefined
          }
          class={[fieldBase, style.class].join(' ')}
        />
      )}
    </FieldLayout>
  )
}
