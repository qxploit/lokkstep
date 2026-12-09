import { createSignal } from 'solid-js'

export const themeOptions = ['system', 'dark', 'light'] as const
export type Theme = (typeof themeOptions)[number]

const storageKey = 'lokkstep.theme'

function readTheme(): Theme {
  try {
    const saved = localStorage.getItem(storageKey)
    if (saved === 'dark' || saved === 'light') return saved
  } catch {
    // Storage can be unavailable in private or restricted contexts.
  }
  return 'system'
}

const [theme, updateTheme] = createSignal<Theme>(readTheme())

function applyTheme(value: Theme) {
  // Keystone handles system preference through its media queries.
  if (value === 'system') document.documentElement.removeAttribute('data-theme')
  else document.documentElement.dataset.theme = value
}

applyTheme(theme())

export { theme }

export function setTheme(value: Theme) {
  updateTheme(value)
  applyTheme(value)
  try {
    localStorage.setItem(storageKey, value)
  } catch {
    // The current window still uses the selected theme.
  }
}
