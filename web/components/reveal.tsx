"use client";

// Scroll reveal wrapper. Sections start slightly lowered and fade in once
// when they enter the viewport. The hidden start state only exists when
// JavaScript is active (see [data-reveal] in globals.css), users who prefer
// reduced motion see no movement, and content is never trapped invisible.
import { useEffect, useRef } from "react";
import type { ReactNode } from "react";

type RevealProps = {
  children: ReactNode;
  className?: string;
};

/** Wraps a section and reveals it with a short fade once it scrolls into view. */
export function Reveal({ children, className }: RevealProps) {
  const elementRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    const element = elementRef.current;
    if (!element) {
      return;
    }
    // Reduced motion: globals.css already shows the content; nothing to do.
    if (window.matchMedia("(prefers-reduced-motion: reduce)").matches) {
      element.dataset.revealed = "";
      return;
    }
    const observer = new IntersectionObserver(
      (entries) => {
        for (const entry of entries) {
          if (entry.isIntersecting) {
            entry.target.setAttribute("data-revealed", "");
            observer.unobserve(entry.target);
          }
        }
      },
      // Reveal a little before the section is fully in view.
      { rootMargin: "0px 0px -10% 0px" },
    );
    observer.observe(element);
    return () => observer.disconnect();
  }, []);

  return (
    <div ref={elementRef} data-reveal="" className={className}>
      {children}
    </div>
  );
}
