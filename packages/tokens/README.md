# @lokkstep/tokens

Design tokens of the Keystone identity, generated from
`brand/keystone/tokens.json` (the brand source of truth).

```css
@import "tailwindcss";
@import "@lokkstep/tokens/tokens.css"; /* or a relative path to dist/tokens.css */
@import "@lokkstep/tokens/tailwind.css";
```

- Dark theme by default; light with `data-theme="light"` on `<html>` or from
  the system preference when no theme is forced (`data-theme="dark"` forces dark).
- Variables: `--lk-canvas`, `--lk-surface`, `--lk-raised`, `--lk-border`,
  `--lk-text`, `--lk-muted`, `--lk-action`, `--lk-on-action`, `--lk-focus`,
  `--lk-success`, `--lk-warning`, `--lk-danger`, `--lk-info`,
  `--lk-neutral-1..12`, `--lk-brand-*`, `--lk-radius-*`, `--lk-space-*`,
  `--lk-shadow-*`, `--lk-duration-*`, `--lk-ease`, `--lk-font-ui`,
  `--lk-font-mono`, `--lk-text-<step>-size|line-height|weight`.
- Tailwind utilities: `bg-canvas`, `bg-surface`, `text-muted`, `border-border`,
  `bg-action text-on-action`, `ring-focus`, `rounded-medium`, `shadow-raised`,
  `text-body`, `font-sans`, `ease-standard`...

Regenerate after editing the source: `bun run build` in this folder.
