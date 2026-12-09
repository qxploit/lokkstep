import { Dialog as KobalteDialog } from '@kobalte/core/dialog'
import { DropdownMenu as KobalteDropdownMenu } from '@kobalte/core/dropdown-menu'
import { Popover as KobaltePopover } from '@kobalte/core/popover'
import { Toast as KobalteToast, toaster } from '@kobalte/core/toast'
import { Tooltip as KobalteTooltip } from '@kobalte/core/tooltip'
import type { JSX, ParentProps } from 'solid-js'
import { createContext, createUniqueId, For, Show, useContext } from 'solid-js'
import { Portal } from 'solid-js/web'
import { Button } from './controls'
import { Icon } from './icon'
import { buttonBase, menuItem, overlayBase } from './styles'

type OverlayProps = { mount?: Node; class?: string }
const triggerStyle = [
  buttonBase,
  'min-h-8 border border-border bg-surface px-3 text-text hover:bg-raised',
].join(' ')

export function Dialog(
  props: ParentProps<
    OverlayProps & {
      title: string
      description?: JSX.Element
      trigger?: JSX.Element
      open?: boolean
      onOpenChange?: (open: boolean) => void
      onOpenAutoFocus?: (event: Event) => void
      onCloseAutoFocus?: (event: Event) => void
    }
  >,
) {
  let previousFocus: HTMLElement | undefined
  return (
    <KobalteDialog open={props.open} onOpenChange={props.onOpenChange}>
      <Show when={props.trigger}>
        <KobalteDialog.Trigger class={triggerStyle}>{props.trigger}</KobalteDialog.Trigger>
      </Show>
      <KobalteDialog.Portal mount={props.mount}>
        <KobalteDialog.Overlay class="fixed inset-0 z-40 bg-black/55 lk-dialog-backdrop" />
        <KobalteDialog.Content
          class={[
            overlayBase,
            'lk-dialog fixed top-[12dvh] left-1/2 max-h-[78dvh] w-[calc(100%-2rem)] max-w-lg -translate-x-1/2 overflow-y-auto p-5',
            props.class,
          ].join(' ')}
          onOpenAutoFocus={(event) => {
            // A controlled dialog may have no Kobalte trigger, such as a row detail or command palette.
            previousFocus =
              document.activeElement instanceof HTMLElement ? document.activeElement : undefined
            props.onOpenAutoFocus?.(event)
          }}
          onCloseAutoFocus={(event) => {
            props.onCloseAutoFocus?.(event)
            if (!event.defaultPrevented && !props.trigger && previousFocus?.isConnected) {
              event.preventDefault()
              previousFocus.focus({ preventScroll: true })
            }
          }}
        >
          <header class="mb-4 pr-10">
            <KobalteDialog.Title class="text-heading font-semibold">
              {props.title}
            </KobalteDialog.Title>
            <Show when={props.description}>
              <KobalteDialog.Description class="mt-1 text-caption text-muted">
                {props.description}
              </KobalteDialog.Description>
            </Show>
          </header>
          {props.children}
          <KobalteDialog.CloseButton
            class={[
              buttonBase,
              'absolute top-3 right-3 size-8 text-muted hover:bg-surface hover:text-text',
            ].join(' ')}
            aria-label="Close"
          >
            <Icon name="close" size={18} />
          </KobalteDialog.CloseButton>
        </KobalteDialog.Content>
      </KobalteDialog.Portal>
    </KobalteDialog>
  )
}

type Placement = 'top' | 'bottom' | 'left' | 'right'

export function Popover(
  props: ParentProps<
    OverlayProps & {
      title: string
      trigger: JSX.Element
      triggerLabel?: string
      triggerClass?: string
      placement?: Placement | `${Placement}-${'start' | 'end'}`
      open?: boolean
      onOpenChange?: (open: boolean) => void
    }
  >,
) {
  return (
    <KobaltePopover
      gutter={6}
      placement={props.placement ?? 'bottom-start'}
      open={props.open}
      onOpenChange={props.onOpenChange}
    >
      <KobaltePopover.Trigger
        class={props.triggerClass ? [buttonBase, props.triggerClass].join(' ') : triggerStyle}
        aria-label={props.triggerLabel}
      >
        {props.trigger}
      </KobaltePopover.Trigger>
      <KobaltePopover.Portal mount={props.mount}>
        <KobaltePopover.Content
          class={[overlayBase, 'lk-flyout max-w-72 p-3', props.class].join(' ')}
        >
          <KobaltePopover.Title class="mb-1 text-label font-semibold">
            {props.title}
          </KobaltePopover.Title>
          {props.children}
        </KobaltePopover.Content>
      </KobaltePopover.Portal>
    </KobaltePopover>
  )
}

export function Tooltip(
  props: ParentProps<
    OverlayProps & {
      content: string
      label?: string
      onClick?: JSX.EventHandler<HTMLButtonElement, MouseEvent>
    }
  >,
) {
  return (
    <KobalteTooltip gutter={6} placement="top">
      <KobalteTooltip.Trigger
        class={[buttonBase, 'size-8 text-muted hover:bg-raised hover:text-text', props.class].join(
          ' ',
        )}
        aria-label={props.label ?? props.content}
        onClick={props.onClick}
      >
        {props.children}
      </KobalteTooltip.Trigger>
      <KobalteTooltip.Portal mount={props.mount}>
        <KobalteTooltip.Content
          class={[overlayBase, 'lk-flyout max-w-56 px-2 py-1 text-caption'].join(' ')}
        >
          {props.content}
        </KobalteTooltip.Content>
      </KobalteTooltip.Portal>
    </KobalteTooltip>
  )
}

export function DropdownMenu(
  props: OverlayProps & {
    trigger: JSX.Element
    label?: string
    items: readonly { label: string; onSelect: () => void; disabled?: boolean }[]
  },
) {
  return (
    <KobalteDropdownMenu gutter={6} placement="bottom-start">
      <KobalteDropdownMenu.Trigger class={triggerStyle} aria-label={props.label}>
        {props.trigger}
      </KobalteDropdownMenu.Trigger>
      <KobalteDropdownMenu.Portal mount={props.mount}>
        <KobalteDropdownMenu.Content
          class={[overlayBase, 'lk-flyout min-w-36 p-1 outline-none', props.class].join(' ')}
        >
          <For each={props.items}>
            {(item) => (
              <KobalteDropdownMenu.Item
                class={menuItem}
                disabled={item.disabled}
                onSelect={item.onSelect}
              >
                {item.label}
              </KobalteDropdownMenu.Item>
            )}
          </For>
        </KobalteDropdownMenu.Content>
      </KobalteDropdownMenu.Portal>
    </KobalteDropdownMenu>
  )
}

export function Toast(props: { toastId: number; title: string; description?: string }) {
  return (
    <KobalteToast
      toastId={props.toastId}
      class={[overlayBase, 'lk-flyout flex items-start gap-3 p-3'].join(' ')}
    >
      <div class="min-w-0 flex-1">
        <KobalteToast.Title class="text-label font-semibold">{props.title}</KobalteToast.Title>
        <Show when={props.description}>
          <KobalteToast.Description class="mt-1 text-caption text-muted">
            {props.description}
          </KobalteToast.Description>
        </Show>
      </div>
      <KobalteToast.CloseButton
        as={Button}
        size="sm"
        variant="ghost"
        aria-label="Dismiss notification"
      >
        <Icon name="close" size={15} />
      </KobalteToast.CloseButton>
    </KobalteToast>
  )
}

type Notify = (title: string, description?: string) => number
const ToastContext = createContext<Notify>()

function showToast(title: string, description?: string, region?: string) {
  return toaster.show(
    (notification) => (
      <Toast toastId={notification.toastId} title={title} description={description} />
    ),
    { region },
  )
}

export const toast: Notify = (title, description) => showToast(title, description)

export function useToast(): Notify {
  return useContext(ToastContext) ?? toast
}

export function ToastProvider(props: ParentProps<{ mount?: Node }>) {
  const parentRegion = useContext(ToastContext)
  const regionId = parentRegion || props.mount ? createUniqueId() : undefined
  return (
    <ToastContext.Provider value={(title, description) => showToast(title, description, regionId)}>
      {props.children}
      <Portal mount={props.mount}>
        <KobalteToast.Region
          regionId={regionId}
          class="fixed right-4 bottom-4 z-50 w-[min(24rem,calc(100%-2rem))]"
          limit={3}
        >
          <KobalteToast.List class="grid gap-2" />
        </KobalteToast.Region>
      </Portal>
    </ToastContext.Provider>
  )
}
