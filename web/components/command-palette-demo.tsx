"use client";

// Animated command palette inside the hero app mock. It loops through the
// real interaction: open, type a query, show matching results, close. Users
// who prefer reduced motion get the finished state with no animation, and
// the component renders nothing focusable because the whole hero visual is
// decorative (aria-hidden on the parent).
import { useEffect, useState } from "react";
import { Kbd } from "@/components/kbd";

// The query and results are fixed demo content, not live data.
const demoQuery = "billing page";

const demoResults = [
  { kind: "Task", title: "Ship the billing page" },
  { kind: "Task", title: "Review billing page copy" },
  { kind: "Doc", title: "Billing page spec" },
];

/** Search glyph on the Keystone 24 x 24 icon grid. */
function SearchIcon() {
  return (
    <svg
      aria-hidden="true"
      viewBox="0 0 24 24"
      width={16}
      height={16}
      fill="none"
      stroke="currentColor"
      strokeWidth="1.5"
      strokeLinecap="square"
      strokeLinejoin="bevel"
    >
      <path d="M15 15l5 5M17 10a7 7 0 1 1-14 0 7 7 0 0 1 14 0z" />
    </svg>
  );
}

/** Runs the open, type, results, close loop and renders the palette overlay. */
export function CommandPaletteDemo() {
  // Server render shows the closed palette with its shortcut hint; the effect
  // either starts the loop or, for reduced motion, jumps to the final state.
  const [isOpen, setIsOpen] = useState(false);
  const [typedLength, setTypedLength] = useState(0);

  useEffect(() => {
    if (window.matchMedia("(prefers-reduced-motion: reduce)").matches) {
      // Final state, no animation: palette open with the full query typed.
      setIsOpen(true);
      setTypedLength(demoQuery.length);
      return;
    }

    let cancelled = false;
    const timers: number[] = [];
    const wait = (ms: number) =>
      new Promise<void>((resolve) => {
        timers.push(window.setTimeout(resolve, ms));
      });

    const runLoop = async () => {
      while (!cancelled) {
        setIsOpen(false);
        setTypedLength(0);
        await wait(1600);
        if (cancelled) return;
        setIsOpen(true);
        await wait(600);
        for (let next = 1; next <= demoQuery.length; next += 1) {
          if (cancelled) return;
          setTypedLength(next);
          await wait(55);
        }
        // Hold the results long enough to read them, then start over.
        await wait(2600);
      }
    };
    runLoop();

    return () => {
      cancelled = true;
      for (const timer of timers) {
        window.clearTimeout(timer);
      }
    };
  }, []);

  const isComplete = typedLength === demoQuery.length;

  return (
    <div className="pointer-events-none absolute inset-0 flex items-start justify-center px-4 pt-10 sm:pt-14">
      {isOpen ? (
        <div className="w-full max-w-sm rounded-large border border-border bg-raised shadow-overlay">
          <div className="flex items-center gap-2 border-b border-border px-4 py-3 text-muted">
            <SearchIcon />
            <span className="font-mono text-label text-text">
              {demoQuery.slice(0, typedLength)}
              <span aria-hidden="true" className="animate-caret ml-0.5 inline-block h-4 w-px translate-y-0.5 bg-action [animation:caret-blink_1s_steps(1)_infinite]" />
            </span>
          </div>
          {isComplete ? (
            <ul className="p-2 text-label">
              {demoResults.map((result, index) => (
                <li
                  key={result.title}
                  className={`flex items-center justify-between gap-4 rounded-medium px-3 py-2 ${
                    index === 0 ? "bg-surface text-text" : "text-muted"
                  }`}
                >
                  <span className="truncate">{result.title}</span>
                  <span className="shrink-0 font-mono text-caption text-muted">{result.kind}</span>
                </li>
              ))}
            </ul>
          ) : null}
        </div>
      ) : (
        // The hint that summons the palette, echoing the keyboard-first story.
        <div className="flex items-center gap-2 rounded-full border border-border bg-raised px-4 py-2 text-label text-muted shadow-overlay">
          <span>Press</span>
          <Kbd>Ctrl</Kbd>
          <span aria-hidden="true">+</span>
          <Kbd>K</Kbd>
        </div>
      )}
    </div>
  );
}
