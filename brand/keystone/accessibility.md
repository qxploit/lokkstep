# Accessibility

Use the semantic pairs in `tokens.json`. For WCAG 2.2 AA, normal text needs at least 4.5:1, large text at least 3:1, and meaningful control boundaries and state indicators at least 3:1 against adjacent colors. Large text starts at 24 CSS px regular or about 18.67 CSS px bold. Pair status color with a label or distinct symbol. [WCAG 2.2](https://www.w3.org/TR/WCAG22/).

| Surface | Text | Filled action | Focus |
| --- | --- | --- | --- |
| Light | Graphite `#241C16` or muted `#68584A` | White `#FFFFFF` on rust `#8A3C0E` (7.68:1) | Rust `#8A3C0E` |
| Dark | Warm ink `#FAF4EA` or muted `#C3B7A9` | Deep brown `#291B10` on amber `#FFC06A` (10.33:1) | Amber `#FFC06A` |

Use a 2 CSS px `:focus-visible` outline with a 2 CSS px offset. Keep the entire outline visible and add a contrasting separator or change its color where the adjacent surface matches it. Preserve a visible system outline in forced-colors mode. Make every action operable by keyboard and keep focused controls clear of sticky overlays.

Use 14 px for normal body text, 13 px for labels and 12 px for captions. Product glyphs render at 16 or 20 px in navigation and 24 px in feature views. Use at least 24 x 24 CSS px for actionable targets as a kit baseline and aim for 44 x 44 CSS px on touch layouts. Give icon-only controls accessible names and hide decorative glyphs from assistive technology when the adjacent text supplies the label.

Keep the primary lockup at 116 CSS px wide, the stacked lockup at 120 CSS px, and the standalone symbol at 16 CSS px or larger. Use the pixel-aligned small symbol at 16 to 20 px.
