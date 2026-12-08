# Motion

Use `cubic-bezier(.2,.65,.3,1)` for Keystone transitions. The values below match `tokens.json`.

| Duration | Use |
| --- | --- |
| 0 ms | Focus, selections, validation feedback and reduced-motion state changes. |
| 90 ms | Hover and pressed changes to fill, border or shadow. |
| 150 ms | Menus and popovers entering or leaving. Fade and move at most 4 px. |
| 240 ms | Dialogs and panels entering or leaving. Fade and move at most 8 px. |

Animate opacity and transform on overlays. Keep text, navigation anchors and focus indicators fixed. When an overlay opens, move focus to its appropriate target immediately. Restore focus to the trigger when it closes. Update status text when the state changes.

With `prefers-reduced-motion: reduce`, use 0 ms, remove travel and stop decorative loops. Show loading as a readable status and use determinate progress when a measurable value exists.
