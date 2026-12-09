# @lokkstep/ui

Keystone components for SolidJS. The app imports the shared token CSS and Tailwind
utilities, then scans this package's source with Tailwind's @source directive.
The component entry point includes the overlay motion styles. Interactive controls
use Kobalte for keyboard behavior and state. Input and Textarea retain native
events, refs, and form attributes.

Give icon-only controls a label. Icon itself is decorative by default and
accepts a label for standalone graphics. Use tone alongside text for status
indicators. Overlay components accept a mount node for previews whose theme
differs from the document theme.

Mount ToastProvider near the application root. Use useToast() from its descendants,
or toast() for the default application region. The command palette handles
Ctrl+K and Cmd+K, arrow keys, Enter, and Escape. Pass hotkey={false} to an embedded
preview with its own open button.

## Regenerate the Keystone icons

From the repository root, run:

    bun packages/ui/scripts/generate-icons.mjs
    bun x biome format --write packages/ui/src/keystone-icons.ts

The script copies the path for each of the 36 SVGs in brand/keystone/icons
into src/keystone-icons.ts. It checks the view box and stroke attributes before
copying. Icon renders the paths in currentColor using the Keystone stroke.
iconNames lists the Keystone catalogue, and Icon also supports interface controls
such as plus, close, and chevron-down.
