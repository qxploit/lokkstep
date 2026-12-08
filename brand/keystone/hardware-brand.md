# Keystone hardware and packaging design brief

These drawings communicate visual intent. The manufacturer must establish production dimensions, tooling, tolerances, materials, safety markings, and approved port layouts independently. All dimensions below are concept targets in mm. Measure the printed or etched artwork by its visible bounds.

## Placement and scale

| Item | Placement | Target |
| --- | --- | --- |
| Mini PC front | Wordmark at left, aligned optically with the port centers and power button | 40 mm wide, about 11 mm from the left chassis edge on a 120 mm wide face |
| Mini PC top | Center the symbol on the lid | 22 mm wide on a 120 mm square lid |
| Mini PC back | Center USB, video, network, and power labels below their corresponding ports | Letter height about 2 mm. Final positions follow the actual I/O layout |
| Keyboard | Symbol on upper left rail, outside the key field | 7 mm wide on a roughly 330 mm wide keyboard |
| Mouse | Symbol centered across the palm rest, below the scroll wheel and status light | 10.5 mm wide on a roughly 62 mm wide shell |
| Monitor | Center the lockup optically in the upper portion of the active boot screen, with the progress line below | Lockup width about 50 percent of the active screen, or 260 mm on a 520 mm wide screen. Set the physical status light near the lower right corner |
| Badge front | Lockup at upper left. Position the chip below it and place the photo on the right | 85.6 × 54 mm card. Lockup 26 mm wide, about 5 mm from the left and top edges. Chip area 12.5 × 10 mm, at x 5.5 mm and y 17.4 mm. Photo area 25 × 28 mm, at x 55.6 mm and y 15 mm |
| Badge back | Align lockup and return instructions with the left margin. Keep the badge ID at lower left | 26 mm lockup width and about 5 mm from the top and left edges |
| Carton front | Lockup upper left, product name lower left | Concept panel 180 × 60 mm. Lockup 67 mm wide, about 12 mm from the left and top edges |
| Carton side | Symbol upper left, product name lower left, variable label area at right | Concept panel 180 × 60 mm. Symbol 10 mm wide and label zone about 57 × 38 mm |
| Carton top | Center the symbol and place the joint motif in the lower right | Concept panel 180 × 180 mm. Symbol 50 mm wide |
| Unboxing insert | Lockup upper left above the rule and three setup steps | Concept card 148 × 104 mm. Lockup 51 mm wide, about 10 mm from the left and top edges |

Keep the diagonal joint free of vents, seams, connectors, text, and labels. Preserve at least six logo design units of clear space. On the badge, use the photo boundary as a crop and keep the face centered. Final chip and antenna geometry comes from the card supplier.

## Colors and finishes

Pantone-style color descriptions are visual cues for swatch selection. Hex values are exact digital references. Evaluate matched physical samples under both daylight and typical office lighting.

| Color | Description | Hex | Application |
| --- | --- | --- | --- |
| Graphite | Deep warm black with a brown undertone | `#241C16` | Chassis, mouse shell, keyboard frame, carton field |
| Dark neutral 4 | Soot brown with a warm gray cast | `#37312B` | Device top panels and surface breaks |
| Paper | Warm ivory | `#FBF8F2` | Boot lockup letters, carton label field, insert and badge back |
| Sand | Warm pale beige | `#DFCDB7` | Etch appearance target and badge chip area illustration |
| Amber | Soft golden orange | `#FFC06A` | Status LED, dark field symbol, boot progress |
| Rust | Deep burnt orange | `#8A3C0E` | Symbol and labels on paper |

- Specify a matte appearance for chassis, mouse shell, and keyboard frame. Use low-sheen keycaps and carton stock. Use a matte badge overlay through the photo region.
- Use a single-color laser etch for chassis and peripheral marks. Aim for the sand appearance while preserving the open joint. Check a sample at actual size for edge buildup, contrast, and legibility.
- Use a diffused amber status LED. Match the perceived glow to `#FFC06A` by eye on the assembled device, at normal viewing distance.
- Request material proofs for the dark carton field, amber mark, and warm paper. Apply the artwork to the supplier's approved dieline and reserve its required label and production marking zones.
