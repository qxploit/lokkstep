"use client";

// Theme toggle for the site header. The site is dark by default; this button
// flips data-theme on <html> and persists the choice in localStorage, where
// the inline script in app/layout.tsx reads it back before the next paint.
import { useEffect, useState } from "react";

/** The two themes the design tokens support. */
type Theme = "dark" | "light";

/** Storage key shared with the inline script in app/layout.tsx. */
const storageKey = "lokkstep-theme";

/** Sun and moon glyphs drawn on the Keystone 24 x 24 icon grid. */
function ThemeGlyph({ theme }: { theme: Theme }) {
  return (
    <svg
      aria-hidden="true"
      viewBox="0 0 24 24"
      width={18}
      height={18}
      fill="none"
      stroke="currentColor"
      strokeWidth="1.5"
      strokeLinecap="square"
      strokeLinejoin="bevel"
    >
      {theme === "dark" ? (
        // Moon: shown while the site is dark, the click switches to light.
        <path d="M20 14A8 8 0 0 1 10 4a8 8 0 1 0 10 10z" />
      ) : (
        // Sun: shown while the site is light, the click switches to dark.
        <>
          <path d="M17 12a5 5 0 1 1-10 0 5 5 0 0 1 10 0z" />
          <path d="M12 2v3m0 14v3M2 12h3m14 0h3M5 5l2 2m10 10 2 2M19 5l-2 2M7 17l-2 2" />
        </>
      )}
    </svg>
  );
}

/** Renders a small icon button that switches between the dark and light theme. */
export function ThemeToggle() {
  // The server cannot know the stored theme, so the first render assumes the
  // dark default and the effect syncs with what the inline script applied.
  const [theme, setTheme] = useState<Theme>("dark");

  useEffect(() => {
    const applied = document.documentElement.dataset.theme;
    if (applied === "light") {
      setTheme("light");
    }
  }, []);

  /** Applies a theme to the document and remembers it for the next visit. */
  function applyTheme(next: Theme) {
    document.documentElement.dataset.theme = next;
    try {
      localStorage.setItem(storageKey, next);
    } catch {
      // Private browsing can refuse storage; the theme then lasts one visit.
    }
    setTheme(next);
  }

  const nextTheme: Theme = theme === "dark" ? "light" : "dark";

  return (
    <button
      type="button"
      onClick={() => applyTheme(nextTheme)}
      aria-label={`Switch to ${nextTheme} theme`}
      title={`Switch to ${nextTheme} theme`}
      className="inline-flex h-9 w-9 items-center justify-center rounded-medium border border-border text-muted transition-colors duration-90 hover:border-action hover:text-text"
    >
      <ThemeGlyph theme={theme} />
    </button>
  );
}
