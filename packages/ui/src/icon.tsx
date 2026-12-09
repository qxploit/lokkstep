import type { JSX } from 'solid-js'
import { keystonePaths } from './keystone-icons'

const utilityPaths = {
  home: 'M3 11l9-8 9 8M5 10v10h14V10M10 20v-6h4v6',
  plus: 'M12 5v14M5 12h14',
  more: 'M5 12h1m5 0h2m5 0h1',
  'chevron-down': 'm6 9 6 6 6-6',
  close: 'm6 6 12 12M18 6 6 18',
  check: 'm5 12 4 4L19 6',
  'arrow-right': 'M4 12h15m-6-6 6 6-6 6',
  logout: 'M10 4H4v16h6m-1-8h11m-4-4 4 4-4 4',
  filter: 'M4 5h16l-6 7v5l-4 2v-7z',
  sun: 'M8 8h8v8H8zM12 2v3m0 14v3M2 12h3m14 0h3M4 4l2 2m12 12 2 2M4 20l2-2M18 6l2-2',
  moon: 'M20 15A9 9 0 0 1 9 4a9 9 0 1 0 11 11z',
  monitor: 'M3 5h18v12H3zm9 12v4m-5 0h10',
  command:
    'M8 8h8v8H8zM8 8H5a2 2 0 1 1 2-2v2m9 0h3a2 2 0 1 0-2-2v2m-9 8H5a2 2 0 1 0 2 2v-2m9 0h3a2 2 0 1 1-2 2v-2',
  menu: 'M4 6h16M4 12h16M4 18h16',
} as const

const paths = { ...keystonePaths, ...utilityPaths }

export type IconName = keyof typeof paths
export const iconNames = Object.keys(keystonePaths) as (keyof typeof keystonePaths)[]

export function Icon(props: {
  name: IconName
  size?: number
  label?: string
  class?: string
}): JSX.Element {
  return (
    <svg
      xmlns="http://www.w3.org/2000/svg"
      viewBox="0 0 24 24"
      width={props.size ?? 20}
      height={props.size ?? 20}
      role={props.label ? 'img' : undefined}
      aria-label={props.label}
      aria-hidden={props.label ? undefined : true}
      class={props.class ?? 'shrink-0'}
    >
      <path
        d={paths[props.name]}
        fill="none"
        stroke="currentColor"
        stroke-width="1.5"
        stroke-linecap="square"
        stroke-linejoin="bevel"
      />
    </svg>
  )
}
