# Lokkstep: 02 True North, Color Palette

Deep pine greens for calm, premium surfaces. Bright mint as the guiding accent. Warm cream for light mode. All ratios below were computed with the WCAG 2.x relative luminance formula.

## Brand Colors

| Role | Name | Hex | Usage |
| --- | --- | --- | --- |
| Accent | Mint | `#5CE8B5` | The star in the mark, highlights, focus rings on dark, success on dark |
| Primary | Pine 500 | `#12896B` | Graphics and large text only (see restriction below) |
| Primary | Pine 600 | `#0C6B53` | Primary button background with white text, symbol tile |
| Primary | Pine 700 | `#0A5C46` | Button hover, primary links and accent text on cream |
| Light base | Cream | `#FAF8F2` | Light theme app background, marketing surfaces |
| Light surface | Paper | `#F3F0E8` | Light theme raised surfaces, cards |

## Pine Scale (Dark Theme)

| Step | Hex | Role in dark theme |
| --- | --- | --- |
| 950 | `#0A1512` | App background |
| 900 | `#0F1E19` | Raised surface |
| 850 | `#122420` | Deep panels, sidebar |
| 800 | `#142822` | Cards |
| 700 | `#1B352D` | Borders, hover states |
| 600 | `#24443A` | Strong borders |
| 500 | `#315749` | Disabled elements |
| 400 | `#4E7263` | Placeholder text (decorative only, 3.46:1 on pine-950, do not use for body) |
| 300 | `#8FA89D` | Secondary text |
| 200 | `#B9CCC3` | Strong secondary text |
| 100 | `#E4F1EA` | Primary text |
| 50 | `#F2F8F5` | High emphasis text |

## Light Theme Roles

| Role | Hex | Usage |
| --- | --- | --- |
| Background | `#FAF8F2` | App and marketing background |
| Surface | `#FFFFFF` | Cards, inputs |
| Surface alt | `#F3F0E8` | Secondary panels, wells |
| Text primary | `#152420` | Headings, body |
| Text secondary | `#4A5F57` | Captions, metadata |
| Link / accent text | `#0A5C46` | Links, active states |

## Semantic Colors

| Meaning | Dark theme | Light theme | Notes |
| --- | --- | --- | --- |
| Success | `#5CE8B5` | `#0C6B53` | Mint doubles as success on dark |
| Warning | `#EDBE5A` | `#986808` | Light value adjusted from `#9A6A0A` (4.45:1, just under AA) to `#986808` (4.58:1, AA pass) |
| Danger | `#F08484` | `#C43D3D` | |
| Info | `#7FB8F0` | `#2563EB` | |

## Verified Contrast Ratios

| Pair | Ratio | WCAG |
| --- | --- | --- |
| pine-100 `#E4F1EA` on pine-950 | 16.01:1 | AAA |
| pine-300 `#8FA89D` on pine-950 | 7.31:1 | AAA |
| white on pine-600 `#0C6B53` | 6.47:1 | AAA |
| white on pine-500 `#12896B` | 4.36:1 | AA large text only, see rule below |
| pine-950 on mint `#5CE8B5` | 12.10:1 | AAA |
| pine-700 `#0A5C46` on cream `#FAF8F2` | 7.51:1 | AAA |
| `#152420` on cream | 15.15:1 | AAA |
| `#4A5F57` on cream | 6.45:1 | AA |
| mint `#5CE8B5` on pine-950 | 12.10:1 | AAA |
| mint `#5CE8B5` on pine-900 | 11.20:1 | AAA |
| mint `#5CE8B5` on pine-800 | 10.07:1 | AAA |
| pine-100 `#E4F1EA` on pine-800 | 13.32:1 | AAA |
| pine-300 `#8FA89D` on pine-800 | 6.09:1 | AA |
| white on pine-700 `#0A5C46` | 7.98:1 | AAA |
| `#152420` on surface `#F3F0E8` | 14.13:1 | AAA |
| `#4A5F57` on surface `#F3F0E8` | 6.02:1 | AA |
| pine-700 `#0A5C46` on white | 7.98:1 | AAA |
| warning dark `#EDBE5A` on pine-950 | 10.73:1 | AAA |
| danger dark `#F08484` on pine-950 | 7.39:1 | AAA |
| info dark `#7FB8F0` on pine-950 | 8.87:1 | AAA |
| success light `#0C6B53` on cream | 6.10:1 | AA |
| warning light `#986808` on cream | 4.58:1 | AA |
| danger light `#C43D3D` on cream | 4.84:1 | AA |
| info light `#2563EB` on cream | 4.87:1 | AA |
| pine-400 `#4E7263` on pine-950 | 3.46:1 | Fails AA, decorative and placeholder only |

## The Pine-500 Rule

Pine 500 `#12896B` with white text reaches only 4.36:1, which fails WCAG AA for body text. Use it for icons, illustrations, chart fills, focus-adjacent decoration, and text at 24px or larger (or 18.66px bold or larger). For buttons and any body-size text on a pine background, use pine 600 `#0C6B53` or darker.
