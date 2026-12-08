// Button: the app's standard button. Kobalte provides the accessible
// behavior (keyboard activation, disabled state, works with any element via
// `as`); this file only adds the Lokkstep look with Tailwind.
import { Button as KobalteButton } from '@kobalte/core/button'
import { splitProps, type ComponentProps } from 'solid-js'

/** Visual styles a button can take. */
export type ButtonVariant = 'primary' | 'secondary' | 'ghost'

/** Tailwind classes for each variant. */
const variantClasses: Record<ButtonVariant, string> = {
  primary: 'bg-emerald-500 text-neutral-950 hover:bg-emerald-400',
  secondary: 'bg-neutral-800 text-neutral-100 hover:bg-neutral-700 border border-neutral-700',
  ghost: 'bg-transparent text-neutral-300 hover:bg-neutral-800 hover:text-neutral-100',
}

/** Classes shared by every variant: size, focus ring, disabled look. */
const baseClasses =
  'inline-flex items-center justify-center gap-2 rounded-md px-3 py-1.5 text-sm font-medium ' +
  'transition-colors outline-none focus-visible:ring-2 focus-visible:ring-emerald-400/60 ' +
  'data-[disabled]:pointer-events-none data-[disabled]:opacity-50'

export type ButtonProps = ComponentProps<typeof KobalteButton> & {
  /** Visual style; defaults to "primary". */
  variant?: ButtonVariant
}

export function Button(props: ButtonProps) {
  // Keep our own props out of what is forwarded to Kobalte (and the DOM).
  const [local, forwarded] = splitProps(props, ['variant', 'class'])

  return (
    <KobalteButton
      class={`${baseClasses} ${variantClasses[local.variant ?? 'primary']} ${local.class ?? ''}`}
      {...forwarded}
    />
  )
}
