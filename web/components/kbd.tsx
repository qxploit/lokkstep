// Keyboard keycap chip, set in IBM Plex Mono per the Keystone type guide.
// Used anywhere the site shows a shortcut, so every keycap looks the same.
import type { ReactNode } from "react";

/** Renders one physical key as a small raised chip. */
export function Kbd({ children }: { children: ReactNode }) {
  return (
    <kbd className="inline-flex min-w-7 items-center justify-center rounded-small border border-border bg-raised px-2 py-1 font-mono text-caption font-medium text-text shadow-raised">
      {children}
    </kbd>
  );
}

/** Renders a full shortcut such as Ctrl + K with visible plus separators. */
export function KeyCombo({ keys }: { keys: string[] }) {
  return (
    <span className="inline-flex items-center gap-1.5">
      {keys.map((key, index) => (
        // The same key can repeat in a combo (rare), so the index keeps the
        // key stable; the list is static per call site.
        // biome-ignore lint/suspicious/noArrayIndexKey: static shortcut list
        <span key={`${key}-${index}`} className="inline-flex items-center gap-1.5">
          {index > 0 ? (
            <span aria-hidden="true" className="text-caption text-muted">
              +
            </span>
          ) : null}
          <Kbd>{key}</Kbd>
        </span>
      ))}
    </span>
  );
}
