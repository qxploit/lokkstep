# Lokkstep: 02 True North, Typography

## Font Pairing

| Role | Typeface | Weights | License |
| --- | --- | --- | --- |
| Display, headings, wordmark | Sora | 400, 600, 700 | SIL Open Font License 1.1 |
| UI and body | IBM Plex Sans | 400, 500, 600 | SIL Open Font License 1.1 |
| Code and command palette | IBM Plex Mono | 400, 500 | SIL Open Font License 1.1 |

Both families are available on Google Fonts (fonts.google.com). Sora is used for the wordmark and all display sizes, IBM Plex Sans carries the dense, keyboard-first UI. Production logo assets must convert the wordmark to outlines so the logo never depends on an installed font.

## Type Scale

| Token | Size / Line height | Font | Weight | Usage |
| --- | --- | --- | --- | --- |
| Marketing hero | 64 / 72 | Sora | 600 | Landing page hero headline |
| Page title | 28 / 36 | Sora | 600 | App page titles, marketing sections |
| Section | 20 / 28 | Sora | 600 | Card titles, settings sections |
| UI body | 14 / 20 | IBM Plex Sans | 400 | Default app text, task titles |
| UI small | 13 / 18 | IBM Plex Sans | 400 | Metadata, timestamps, helper text |
| Label | 12 / 16 | IBM Plex Sans | 500 | Uppercase, letter spacing 0.04em, section labels and tags |
| Mono | 13 / 20 | IBM Plex Mono | 400 | Command palette, code, keyboard hints |

## Fallback Stacks

```css
--font-display: "Sora", "Segoe UI", system-ui, sans-serif;
--font-ui: "IBM Plex Sans", "Segoe UI", system-ui, sans-serif;
--font-mono: "IBM Plex Mono", ui-monospace, "Cascadia Mono", Consolas, monospace;
```

## Usage Notes

- The app is dense: default to UI body 14/20 and reserve Sora for titles so screens stay scannable.
- Labels are always uppercase with 0.04em tracking, never sentence case.
- Use tabular numerals (IBM Plex Sans supports them via font-feature-settings "tnum") in tables, payroll, and CRM figures.
- Line lengths: keep marketing copy under 60 characters per line, UI helper text under 80.
