# Lokkstep Direction 03 Momentum: Palette

Violet brings modern creative energy, coral adds human warmth, and the warm graphite and paper neutrals keep everything calm and premium.

## Brand colors

| Role | Name | Hex | Usage |
| --- | --- | --- | --- |
| Primary | Violet 600 | `#6D4DF2` | Primary button background with white text, symbol tile on light |
| Primary graphic | Violet 500 | `#7C5CFC` | Large graphics, symbol tile on dark |
| Primary hover | Violet 700 | `#5B3EE0` | Button hover, primary text and links on light backgrounds |
| Primary accent on dark | Violet 300 | `#B7A6F7` | Links and accents on dark backgrounds |
| Accent | Coral | `#FF6B5E` | Highlights, the top step in the mark, celebratory moments |
| Ink | Graphite 950 | `#14111D` | Text on coral, deepest background |

## Graphite scale (warm dark neutrals)

| Step | Hex | Role in dark theme | Role in light theme |
| --- | --- | --- | --- |
| 950 | `#14111D` | App background, ink text | Ink text on coral |
| 900 | `#1C1826` | Raised surface | Primary text, headings |
| 850 | `#211C2E` | Deep inset surface | Rare, deep contrast blocks |
| 800 | `#262133` | Cards | Rare, deep contrast blocks |
| 700 | `#2F2942` | Borders, hover states | Rare |
| 600 | `#3B3452` | Strong borders | Rare |
| 500 | `#4C4566` | Disabled elements | Disabled elements |
| 400 | `#6A6284` | Placeholder text | Placeholder text |
| 300 | `#A39FB8` | Secondary text | Not used for text on light |
| 200 | `#C6C2D4` | Tertiary text | Not used for text on light |
| 100 | `#F2F0F8` | Primary text | Not used for text on light |
| 50 | `#F8F7FB` | Highest emphasis text | Not used for text on light |

## Light theme neutrals

| Role | Hex | Usage |
| --- | --- | --- |
| Warm white | `#FAF9F7` | App background |
| Surface | `#FFFFFF` | Cards, raised surfaces |
| Surface alt | `#F1EFEA` | Insets, secondary surfaces |
| Text | `#1C1826` | Primary text |
| Secondary text | `#574F66` | Secondary text, captions |

## Semantic colors

| Role | Dark theme | Light theme |
| --- | --- | --- |
| Success | `#4ADE9C` | `#15803D` |
| Warning | `#F5B83D` | `#B45309` |
| Danger | `#FF7A7A` | `#DC2626` |
| Info | `#7AB8FF` | `#2563EB` |

All semantic pairs were verified against their theme backgrounds and pass WCAG AA for normal text, so no adjustment was needed.

## Verified contrast ratios

Ratios computed with the WCAG 2.x relative luminance formula.

| Foreground | Background | Ratio | Grade |
| --- | --- | --- | --- |
| Graphite 100 `#F2F0F8` | Graphite 950 `#14111D` | 16.49:1 | AAA |
| Graphite 300 `#A39FB8` | Graphite 950 `#14111D` | 7.28:1 | AAA |
| White `#FFFFFF` | Violet 600 `#6D4DF2` | 5.26:1 | AA |
| White `#FFFFFF` | Violet 700 `#5B3EE0` | 6.54:1 | AAA |
| Ink 950 `#14111D` | Coral `#FF6B5E` | 6.67:1 | AAA |
| Violet 700 `#5B3EE0` | White `#FFFFFF` | 6.54:1 | AAA |
| Text `#1C1826` | Warm white `#FAF9F7` | 16.52:1 | AAA |
| Secondary `#574F66` | Warm white `#FAF9F7` | 7.35:1 | AAA |
| Violet 300 `#B7A6F7` | Graphite 950 `#14111D` | 8.70:1 | AAA |
| Graphite 300 `#A39FB8` | Graphite 900 `#1C1826` | 6.80:1 | AA |
| Graphite 100 `#F2F0F8` | Graphite 800 `#262133` | 13.80:1 | AAA |
| Success `#4ADE9C` | Graphite 950 `#14111D` | 10.84:1 | AAA |
| Warning `#F5B83D` | Graphite 950 `#14111D` | 10.47:1 | AAA |
| Danger `#FF7A7A` | Graphite 950 `#14111D` | 7.38:1 | AAA |
| Info `#7AB8FF` | Graphite 950 `#14111D` | 8.98:1 | AAA |
| Success `#15803D` | White `#FFFFFF` | 5.02:1 | AA |
| Warning `#B45309` | White `#FFFFFF` | 5.02:1 | AA |
| Danger `#DC2626` | White `#FFFFFF` | 4.83:1 | AA |
| Info `#2563EB` | White `#FFFFFF` | 5.17:1 | AA |
| Coral `#FF6B5E` | Graphite 950 `#14111D` | 6.67:1 | AAA |

## Usage notes

- Violet 600 is the only violet used behind white text at body sizes.
- Violet 500 is for graphics and large elements only, not for small text on white.
- Coral is an accent, never a large background. Text on coral is always ink 950 `#14111D`.
- Never place coral text or coral shapes directly on violet surfaces. Separate them with a neutral.
- In dark mode, use graphite 300 or lighter for any text that must be read.
