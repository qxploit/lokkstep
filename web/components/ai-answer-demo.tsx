"use client";

// Streaming AI answer for the Native AI bento tile. It types each answer
// character by character, holds it, then moves to the next one. Users who
// prefer reduced motion get the first answer in full with no animation.
import { useEffect, useState } from "react";

// Demo prompts and answers: fixed content, not live model output.
const demoAnswers = [
  {
    prompt: "Draft the weekly update",
    answer:
      "The team shipped the billing page, finished the launch checklist and planned the onboarding flow. Next week: the public launch.",
  },
  {
    prompt: "Summarize open deals",
    answer:
      "Three deals moved forward this week and the September invoice went out. The only open risk is the launch email draft.",
  },
];

/** Runs the typing loop and renders the answer card with its GPU badge. */
export function AiAnswerDemo() {
  // Server render shows the first answer in full; the effect either starts
  // the loop or leaves this finished state in place for reduced motion.
  const [answerIndex, setAnswerIndex] = useState(0);
  const [typedLength, setTypedLength] = useState(demoAnswers[0].answer.length);
  const [isAnimated, setIsAnimated] = useState(false);

  useEffect(() => {
    if (window.matchMedia("(prefers-reduced-motion: reduce)").matches) {
      return;
    }
    setIsAnimated(true);
    setTypedLength(0);

    let cancelled = false;
    let index = 0;
    const timers: number[] = [];
    const wait = (ms: number) =>
      new Promise<void>((resolve) => {
        timers.push(window.setTimeout(resolve, ms));
      });

    const runLoop = async () => {
      while (!cancelled) {
        const { answer } = demoAnswers[index];
        setAnswerIndex(index);
        setTypedLength(0);
        await wait(900);
        for (let next = 1; next <= answer.length; next += 1) {
          if (cancelled) return;
          setTypedLength(next);
          await wait(24);
        }
        // Hold the finished answer long enough to read it.
        await wait(3200);
        index = (index + 1) % demoAnswers.length;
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

  const current = demoAnswers[answerIndex];
  const isComplete = typedLength === current.answer.length;

  return (
    <div aria-hidden="true" className="overflow-hidden rounded-medium border border-border bg-canvas p-4">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <p className="font-mono text-caption text-muted">{current.prompt}</p>
        {/* The honest differentiator: this answer never left the machine. */}
        <p className="inline-flex items-center gap-1.5 rounded-full border border-border bg-raised px-2.5 py-1 text-caption text-muted">
          <span
            className={`h-1.5 w-1.5 rounded-full bg-success ${isAnimated ? "animate-live" : ""}`}
            style={isAnimated ? { animation: "live-pulse 2s ease-in-out infinite" } : undefined}
          />
          Running on your GPU
        </p>
      </div>
      {/* Fixed height keeps the tile steady while answers change. */}
      <p className="mt-3 min-h-20 text-label text-text">
        {current.answer.slice(0, typedLength)}
        {!isComplete ? (
          <span className="ml-0.5 inline-block h-3.5 w-px translate-y-0.5 bg-action [animation:caret-blink_1s_steps(1)_infinite]" />
        ) : null}
      </p>
    </div>
  );
}
