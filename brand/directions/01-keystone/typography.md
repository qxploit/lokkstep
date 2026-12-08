# Lokkstep Typography, Direction 01 Keystone

## Font pairing

| Role | Font | License | Where to get it |
| --- | --- | --- | --- |
| Display, headings, wordmark | Space Grotesk | SIL Open Font License 1.1 | Google Fonts (fonts.google.com/specimen/Space+Grotesk) |
| UI and body | Inter | SIL Open Font License 1.1 | Google Fonts and rsms.me/inter |
| Mono, command palette | JetBrains Mono | SIL Open Font License 1.1 | Google Fonts, fallback ui-monospace |

Space Grotesk is geometric and slightly technical, which matches the architectural feel of the keystone mark. Inter stays quiet and highly legible at the small sizes a dense, keyboard-first app needs.

## Type scale

| Token | Size / line height | Font | Weight | Usage |
| --- | --- | --- | --- | --- |
| Marketing hero | 64 / 72 | Space Grotesk | 600 | Landing page hero headline |
| Page title | 28 / 36 | Space Grotesk | 600 | App page titles, marketing section heads |
| Section | 20 / 28 | Space Grotesk | 600 | Card and section headings |
| UI body | 14 / 20 | Inter | 400 | Default app text |
| UI small | 13 / 18 | Inter | 400 | Dense lists, metadata |
| Label | 12 / 16 | Inter | 500, uppercase, letter spacing 0.04em | Tags, overlines, table headers |
| Mono | 13 / 20 | JetBrains Mono | 400 | Command palette, keyboard shortcuts, code |

## Fallback stacks

- Display: `"Space Grotesk", "Segoe UI", system-ui, sans-serif`
- UI: `"Inter", "Segoe UI", system-ui, sans-serif`
- Mono: `"JetBrains Mono", ui-monospace, "Cascadia Mono", Consolas, monospace`

## Notes

- The wordmark in the SVG logo files is live text set in Space Grotesk 600 with the fallback stack `"Space Grotesk", Inter, Arial, sans-serif`. Production assets must convert the wordmark to outlines so it renders identically everywhere.
- Both brand fonts are SIL OFL, so they can be self-hosted, subsetted, and embedded in the app and in the workstation kit firmware screens without additional licensing.
- Do not letterspace the wordmark or headings tighter than 0. Use the label token for any uppercase text.
