import { Checkbox as KobalteCheckbox } from '@kobalte/core/checkbox'
import { RadioGroup as KobalteRadioGroup } from '@kobalte/core/radio-group'
import { SegmentedControl as KobalteSegmentedControl } from '@kobalte/core/segmented-control'
import { Select as KobalteSelect } from '@kobalte/core/select'
import { Switch as KobalteSwitch } from '@kobalte/core/switch'
import { Tabs as KobalteTabs } from '@kobalte/core/tabs'
import type { JSX } from 'solid-js'
import { For, Show, splitProps } from 'solid-js'
import { Icon } from './icon'
import { fieldBase, focusRing, hoverMotion, menuItem, overlayBase } from './styles'

export function Select(props: {
  label: string
  options: string[]
  value?: string
  defaultValue?: string
  onChange?: (value: string) => void
  placeholder?: string
  name?: string
  disabled?: boolean
  mount?: Node
  class?: string
}) {
  return (
    <KobalteSelect<string>
      options={props.options}
      value={props.value}
      defaultValue={props.defaultValue}
      onChange={(value) => {
        if (value !== null) props.onChange?.(value)
      }}
      name={props.name}
      disabled={props.disabled}
      placeholder={props.placeholder ?? 'Select an option'}
      gutter={6}
      sameWidth
      class={['grid gap-1.5', props.class].join(' ')}
      itemComponent={(item) => (
        <KobalteSelect.Item item={item.item} class={menuItem}>
          <KobalteSelect.ItemLabel>{item.item.rawValue}</KobalteSelect.ItemLabel>
          <KobalteSelect.ItemIndicator>
            <Icon name="check" size={14} />
          </KobalteSelect.ItemIndicator>
        </KobalteSelect.Item>
      )}
    >
      <KobalteSelect.Label class="text-label font-medium">{props.label}</KobalteSelect.Label>
      <KobalteSelect.HiddenSelect />
      <KobalteSelect.Trigger
        class={[fieldBase, 'flex items-center justify-between gap-3 text-left'].join(' ')}
      >
        <KobalteSelect.Value<string>>{(state) => state.selectedOption()}</KobalteSelect.Value>
        <KobalteSelect.Icon as="span">
          <Icon name="chevron-down" size={16} />
        </KobalteSelect.Icon>
      </KobalteSelect.Trigger>
      <KobalteSelect.Portal mount={props.mount}>
        <KobalteSelect.Content class={[overlayBase, 'lk-flyout p-1'].join(' ')}>
          <KobalteSelect.Listbox class="max-h-64 overflow-auto outline-none" />
        </KobalteSelect.Content>
      </KobalteSelect.Portal>
    </KobalteSelect>
  )
}

type BooleanFieldProps = {
  label: string
  description?: string
  name?: string
  checked?: boolean
  defaultChecked?: boolean
  onChange?: (checked: boolean) => void
  disabled?: boolean
  class?: string
}

export function Checkbox(props: BooleanFieldProps & { indeterminate?: boolean }) {
  const [style, state] = splitProps(props, ['label', 'description', 'class'])
  return (
    <KobalteCheckbox
      {...state}
      class={['relative flex items-start gap-2.5', style.class].join(' ')}
    >
      <KobalteCheckbox.Input class="peer" />
      <KobalteCheckbox.Control class="mt-0.5 flex size-[18px] shrink-0 cursor-pointer items-center justify-center rounded-small border border-muted bg-canvas text-on-action peer-focus-visible:outline-2 peer-focus-visible:outline-offset-2 peer-focus-visible:outline-focus data-[checked]:border-action data-[checked]:bg-action data-[disabled]:opacity-50 data-[indeterminate]:border-action data-[indeterminate]:bg-action">
        <KobalteCheckbox.Indicator>
          <Show when={state.indeterminate} fallback={<Icon name="check" size={15} />}>
            <span aria-hidden="true" class="block h-0.5 w-2 bg-current" />
          </Show>
        </KobalteCheckbox.Indicator>
      </KobalteCheckbox.Control>
      <div class="grid gap-0.5">
        <KobalteCheckbox.Label class="min-h-6 cursor-pointer text-label">
          {style.label}
        </KobalteCheckbox.Label>
        <Show when={style.description}>
          <KobalteCheckbox.Description class="text-caption text-muted">
            {style.description}
          </KobalteCheckbox.Description>
        </Show>
      </div>
    </KobalteCheckbox>
  )
}

export function Switch(props: BooleanFieldProps) {
  const [style, state] = splitProps(props, ['label', 'description', 'class'])
  return (
    <KobalteSwitch {...state} class={['relative flex items-start gap-2.5', style.class].join(' ')}>
      <KobalteSwitch.Input class="peer" />
      <KobalteSwitch.Control
        class={[
          'flex h-6 w-10 shrink-0 cursor-pointer items-center rounded-full border border-muted bg-canvas p-0.5 peer-focus-visible:outline-2 peer-focus-visible:outline-offset-2 peer-focus-visible:outline-focus data-[checked]:border-action data-[checked]:bg-action data-[disabled]:opacity-50',
          hoverMotion,
        ].join(' ')}
      >
        <KobalteSwitch.Thumb class="block size-4 rounded-full bg-muted data-[checked]:translate-x-4 data-[checked]:bg-on-action" />
      </KobalteSwitch.Control>
      <div class="grid gap-0.5">
        <KobalteSwitch.Label class="min-h-6 cursor-pointer text-label">
          {style.label}
        </KobalteSwitch.Label>
        <Show when={style.description}>
          <KobalteSwitch.Description class="text-caption text-muted">
            {style.description}
          </KobalteSwitch.Description>
        </Show>
      </div>
    </KobalteSwitch>
  )
}

type Choice = { value: string; label: JSX.Element; disabled?: boolean }
type ChoiceProps = {
  label?: string
  options: readonly Choice[]
  value?: string
  defaultValue?: string
  onChange?: (value: string) => void
  class?: string
}

export function RadioGroup(props: ChoiceProps & { label: string; name?: string }) {
  const [style, state] = splitProps(props, ['label', 'options', 'class'])
  return (
    <KobalteRadioGroup {...state} class={['grid gap-2', style.class].join(' ')}>
      <KobalteRadioGroup.Label class="text-label font-medium">
        {style.label}
      </KobalteRadioGroup.Label>
      <For each={style.options}>
        {(option) => (
          <KobalteRadioGroup.Item
            value={option.value}
            disabled={option.disabled}
            class="relative flex min-h-6 items-center gap-2 data-[disabled]:opacity-50"
          >
            <KobalteRadioGroup.ItemInput class="peer" />
            <KobalteRadioGroup.ItemControl class="flex size-[18px] shrink-0 cursor-pointer items-center justify-center rounded-full border border-muted bg-canvas peer-focus-visible:outline-2 peer-focus-visible:outline-offset-2 peer-focus-visible:outline-focus data-[checked]:border-action">
              <KobalteRadioGroup.ItemIndicator class="size-2.5 rounded-full bg-action" />
            </KobalteRadioGroup.ItemControl>
            <KobalteRadioGroup.ItemLabel class="cursor-pointer text-label">
              {option.label}
            </KobalteRadioGroup.ItemLabel>
          </KobalteRadioGroup.Item>
        )}
      </For>
    </KobalteRadioGroup>
  )
}

export function SegmentedControl(props: ChoiceProps) {
  const [style, state] = splitProps(props, ['label', 'options', 'class'])
  return (
    <KobalteSegmentedControl
      {...state}
      aria-label={style.label ?? 'View'}
      class={[
        'inline-flex w-fit gap-0.5 rounded-medium border border-border bg-canvas p-0.5',
        style.class,
      ].join(' ')}
    >
      <For each={style.options}>
        {(option) => (
          <KobalteSegmentedControl.Item
            value={option.value}
            disabled={option.disabled}
            class="relative data-[disabled]:opacity-50"
          >
            <KobalteSegmentedControl.ItemInput class="peer" />
            <KobalteSegmentedControl.ItemLabel
              class={[
                'flex min-h-7 cursor-pointer items-center rounded-small px-2.5 text-label font-medium text-muted peer-focus-visible:outline-2 peer-focus-visible:outline-offset-2 peer-focus-visible:outline-focus hover:text-text data-[checked]:bg-raised data-[checked]:text-text',
                hoverMotion,
              ].join(' ')}
            >
              {option.label}
            </KobalteSegmentedControl.ItemLabel>
          </KobalteSegmentedControl.Item>
        )}
      </For>
    </KobalteSegmentedControl>
  )
}

export function Tabs(
  props: Omit<ChoiceProps, 'options'> & {
    options: readonly (Choice & { content?: JSX.Element })[]
  },
) {
  const [style, state] = splitProps(props, ['label', 'options', 'class'])
  return (
    <KobalteTabs {...state} class={style.class}>
      <KobalteTabs.List
        aria-label={style.label ?? 'Views'}
        class="flex gap-1 border-b border-border"
      >
        <For each={style.options}>
          {(option) => (
            <KobalteTabs.Trigger
              value={option.value}
              disabled={option.disabled}
              class={[
                'min-h-9 border-b-2 border-transparent px-3 text-label text-muted hover:text-text data-[selected]:border-action data-[selected]:text-text disabled:opacity-50',
                focusRing,
              ].join(' ')}
            >
              {option.label}
            </KobalteTabs.Trigger>
          )}
        </For>
      </KobalteTabs.List>
      <For each={style.options}>
        {(option) => (
          <KobalteTabs.Content value={option.value} class={['pt-3', focusRing].join(' ')}>
            {option.content}
          </KobalteTabs.Content>
        )}
      </For>
    </KobalteTabs>
  )
}
