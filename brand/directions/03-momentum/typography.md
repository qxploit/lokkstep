# Lokkstep Direction 03 Momentum: Typography

## Font pairing

| Role | Font | Weights | License | Source |
| --- | --- | --- | --- | --- |
| Display, headings, wordmark | Outfit | 500, 600, 700 | SIL Open Font License | Google Fonts |
| UI and body | Public Sans | 400, 500, 600, 700 | SIL Open Font License | Google Fonts |
| Code and keyboard hints | JetBrains Mono or ui-monospace stack | 400, 500 | SIL Open Font License | Google Fonts |

Outfit is geometric and friendly with confident rounded forms, which matches the rising step geometry of the mark. Public Sans is a neutral, highly legible workhorse for dense keyboard-first interfaces. Both are free for commercial use under the SIL OFL, and both are available on Google Fonts.

Production note: the wordmark is set in Outfit 600. Final production logo assets should have the wordmark converted to outlines so it renders identically everywhere without a font dependency.

## Fallback stacks

```css
--font-display: "Outfit", "Inter", Arial, sans-serif;
--font-ui: "Public Sans", "Segoe UI", system-ui, sans-serif;
--font-mono: "JetBrains Mono", ui-monospace, "Cascadia Mono", Consolas, monospace;
```

## Type scale

### Marketing

| Style | Font | Size / line height | Weight | Usage |
| --- | --- | --- | --- | --- |
| Hero | Outfit | 64 / 72 | 600 | Landing page hero headline |
| Page title | Outfit | 28 / 36 | 600 | Marketing and app page titles |
| Section | Outfit | 20 / 28 | 600 | Section headings, card titles |

### Product UI

| Style | Font | Size / line height | Weight | Usage |
| --- | --- | --- | --- | --- |
| UI body | Public Sans | 14 / 20 | 400 | Default interface text |
| UI small | Public Sans | 13 / 18 | 400 | Dense lists, metadata, timestamps |
| Label | Public Sans | 12 / 16 | 600 | Uppercase, letter spacing 0.05em, section labels and tags |
| Mono | JetBrains Mono | 13 / 20 | 400 | Code, keyboard shortcuts, IDs |

## Rules

- Headings are always Outfit 600, never italic, never condensed.
- Body text in the app is Public Sans 400 at 14px. Do not go below 12px for readable copy.
- Labels are the only uppercase style. Keep letter spacing at 0.05em.
- Keyboard shortcuts and command palette hints use the mono stack.
- Dark theme body text is graphite 100 `#F2F0F8`, secondary is graphite 300 `#A39FB8`. Light theme body text is `#1C1826`, secondary is `#574F66`.
