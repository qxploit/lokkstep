"use client";

// "From idea to company" interactive journey. An accessible tab list (arrow
// keys, Home and End, roving tabindex) where each step pairs a short story
// with a small coded visual. Steps whose modules have not shipped yet say so
// in the panel, so the section stays honest.
import { useRef, useState } from "react";
import type { KeyboardEvent, ReactNode } from "react";
import { ComingSoonBadge } from "@/components/coming-soon-badge";

/** Shell shared by every step visual: a quiet framed stage. */
function VisualFrame({ children }: { children: ReactNode }) {
  return (
    <div aria-hidden="true" className="flex min-h-48 items-center justify-center rounded-large border border-border bg-canvas p-6">
      {children}
    </div>
  );
}

/** Incorporate: the formation document with a stamped seal. */
function IncorporateVisual() {
  return (
    <VisualFrame>
      <div className="w-full max-w-56 rounded-medium border border-border bg-surface p-4 shadow-raised">
        <p className="font-mono text-caption text-muted">Articles of incorporation</p>
        <div className="mt-3 flex flex-col gap-2">
          <span className="h-1.5 w-full rounded-full bg-neutral-5" />
          <span className="h-1.5 w-4/5 rounded-full bg-neutral-5" />
          <span className="h-1.5 w-3/5 rounded-full bg-neutral-5" />
        </div>
        <div className="mt-4 flex items-center justify-between">
          <span className="flex h-9 w-9 items-center justify-center rounded-full border border-action text-action">
            <svg aria-hidden="true" viewBox="0 0 24 24" width={14} height={14} fill="none" stroke="currentColor" strokeWidth="2.5" strokeLinecap="square">
              <path d="M5 13l4 4 10-11" />
            </svg>
          </span>
          <span className="rounded-full border border-border px-2 py-0.5 text-caption text-success">Filed</span>
        </div>
      </div>
    </VisualFrame>
  );
}

/** Domain: the name search with an available result. */
function DomainVisual() {
  return (
    <VisualFrame>
      <div className="w-full max-w-64">
        <div className="flex items-center gap-2 rounded-medium border border-border bg-surface px-3 py-2.5 shadow-raised">
          <svg aria-hidden="true" viewBox="0 0 24 24" width={14} height={14} fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="square" strokeLinejoin="bevel" className="text-muted">
            <path d="M15 15l5 5M17 10a7 7 0 1 1-14 0 7 7 0 0 1 14 0z" />
          </svg>
          <span className="font-mono text-label text-text">yourcompany.com</span>
        </div>
        <p className="mt-2 flex items-center justify-between rounded-medium border border-border bg-surface px-3 py-2 text-label">
          <span className="font-mono">yourcompany.com</span>
          <span className="text-success">Available</span>
        </p>
      </div>
    </VisualFrame>
  );
}

/** Email: a professional inbox on the new domain. */
function EmailVisual() {
  const rows = [
    { from: "Maya", subject: "Signed contract is back" },
    { from: "Sam", subject: "Launch plan for review" },
  ];
  return (
    <VisualFrame>
      <div className="w-full max-w-72 rounded-medium border border-border bg-surface p-3 shadow-raised">
        <p className="px-1 pb-2 font-mono text-caption text-muted">you@yourcompany.com</p>
        <div className="flex flex-col gap-2">
          {rows.map((row) => (
            <div key={row.subject} className="flex items-center gap-2.5 rounded-small bg-canvas px-2.5 py-2">
              <span className="flex h-6 w-6 shrink-0 items-center justify-center rounded-full bg-raised font-mono text-caption text-muted">
                {row.from.slice(0, 1)}
              </span>
              <div className="min-w-0">
                <p className="text-caption font-medium text-text">{row.from}</p>
                <p className="truncate text-caption text-muted">{row.subject}</p>
              </div>
            </div>
          ))}
        </div>
      </div>
    </VisualFrame>
  );
}

/** Deploy: the finished run of a deployment. */
function DeployVisual() {
  return (
    <VisualFrame>
      <div className="w-full max-w-72 rounded-medium border border-border bg-surface p-4 font-mono text-caption shadow-raised">
        <p className="text-text">$ lokkstep deploy</p>
        <p className="mt-2 text-muted">Building the app</p>
        <p className="text-muted">Starting services</p>
        <p className="mt-2 text-success">Live at app.yourcompany.com</p>
      </div>
    </VisualFrame>
  );
}

/** Get paid: an invoice with its paid state. */
function GetPaidVisual() {
  return (
    <VisualFrame>
      <div className="w-full max-w-56 rounded-medium border border-border bg-surface p-4 shadow-raised">
        <div className="flex items-center justify-between">
          <p className="font-mono text-caption text-muted">Invoice 0042</p>
          <span className="rounded-full border border-border px-2 py-0.5 text-caption text-success">Paid</span>
        </div>
        <p className="mt-3 text-heading font-semibold text-text">$4,800.00</p>
        <div className="mt-3 flex flex-col gap-2">
          <span className="h-1.5 w-full rounded-full bg-neutral-5" />
          <span className="h-1.5 w-2/3 rounded-full bg-neutral-5" />
        </div>
      </div>
    </VisualFrame>
  );
}

/** Manage: the workspace dashboard the company settles into. */
function ManageVisual() {
  const rows = [
    { label: "Launch checklist", width: "w-full" },
    { label: "Billing page", width: "w-4/5" },
    { label: "Onboarding flow", width: "w-1/2" },
  ];
  return (
    <VisualFrame>
      <div className="w-full max-w-64 rounded-medium border border-border bg-surface p-4 shadow-raised">
        <p className="pb-3 font-mono text-caption text-muted">This week</p>
        <div className="flex flex-col gap-3">
          {rows.map((row) => (
            <div key={row.label}>
              <p className="pb-1 text-caption text-text">{row.label}</p>
              <div className="h-1.5 rounded-full bg-canvas">
                <div className={`h-1.5 rounded-full bg-action ${row.width}`} />
              </div>
            </div>
          ))}
        </div>
      </div>
    </VisualFrame>
  );
}

// The six steps. `comingSoon` marks the modules that have not shipped yet,
// which today is every step: the copy never promises what does not exist.
const journeySteps = [
  {
    id: "incorporate",
    name: "Incorporate",
    comingSoon: true,
    description:
      "Answer a short guided flow and Lokkstep prepares the paperwork to form your company, then tracks it to filing.",
    visual: <IncorporateVisual />,
  },
  {
    id: "domain",
    name: "Get a domain",
    comingSoon: true,
    description:
      "Search for a name, register it in a click and keep it managed next to everything else your company runs on.",
    visual: <DomainVisual />,
  },
  {
    id: "email",
    name: "Set up email",
    comingSoon: true,
    description:
      "Professional addresses on your domain for the whole team, provisioned straight from the company directory.",
    visual: <EmailVisual />,
  },
  {
    id: "deploy",
    name: "Deploy",
    comingSoon: true,
    description:
      "Ship your product with managed hosting and databases, without stitching together separate vendors.",
    visual: <DeployVisual />,
  },
  {
    id: "get-paid",
    name: "Get paid",
    comingSoon: true,
    description:
      "Invoice customers from the same place you track the deal, and see payment land against the work.",
    visual: <GetPaidVisual />,
  },
  {
    id: "manage",
    name: "Manage",
    comingSoon: true,
    description:
      "Run the day to day in the workspace: tasks, chat, docs, email, calendar, CRM and search, with the AI assistant at your side.",
    visual: <ManageVisual />,
  },
];

/** Renders the tab list, the step panels and their visuals. */
export function JourneyTabs() {
  const [selectedIndex, setSelectedIndex] = useState(0);
  const tabRefs = useRef<(HTMLButtonElement | null)[]>([]);

  /** Moves selection and focus together, per the tabs pattern. */
  function selectTab(index: number) {
    setSelectedIndex(index);
    tabRefs.current[index]?.focus();
  }

  /** Arrow keys, Home and End move between tabs with automatic activation. */
  function handleKeyDown(event: KeyboardEvent<HTMLDivElement>) {
    const lastIndex = journeySteps.length - 1;
    let nextIndex: number | null = null;
    if (event.key === "ArrowRight") {
      nextIndex = selectedIndex === lastIndex ? 0 : selectedIndex + 1;
    } else if (event.key === "ArrowLeft") {
      nextIndex = selectedIndex === 0 ? lastIndex : selectedIndex - 1;
    } else if (event.key === "Home") {
      nextIndex = 0;
    } else if (event.key === "End") {
      nextIndex = lastIndex;
    }
    if (nextIndex !== null) {
      event.preventDefault();
      selectTab(nextIndex);
    }
  }

  return (
    <div className="mt-10">
      {/* Tab strip: wraps on small screens instead of scrolling away. */}
      <div
        role="tablist"
        aria-label="Journey steps"
        onKeyDown={handleKeyDown}
        className="flex flex-wrap gap-2"
      >
        {journeySteps.map((step, index) => (
          <button
            key={step.id}
            ref={(element) => {
              tabRefs.current[index] = element;
            }}
            type="button"
            role="tab"
            id={`journey-tab-${step.id}`}
            aria-selected={selectedIndex === index}
            aria-controls={`journey-panel-${step.id}`}
            tabIndex={selectedIndex === index ? 0 : -1}
            onClick={() => setSelectedIndex(index)}
            className={`rounded-full border px-4 py-2 text-label font-medium transition-colors duration-90 ${
              selectedIndex === index
                ? "border-action bg-action text-on-action"
                : "border-border bg-surface text-muted hover:text-text"
            }`}
          >
            <span className="mr-1.5 font-mono text-caption">{index + 1}</span>
            {step.name}
          </button>
        ))}
      </div>

      {journeySteps.map((step, index) => (
        <div
          key={step.id}
          role="tabpanel"
          id={`journey-panel-${step.id}`}
          aria-labelledby={`journey-tab-${step.id}`}
          hidden={selectedIndex !== index}
          // WAI-ARIA tabs pattern: the panel is focusable because its visual
          // holds no focusable element, so Tab lands on the step content.
          // biome-ignore lint/a11y/noNoninteractiveTabindex: tabpanel focus per the WAI-ARIA tabs pattern
          tabIndex={0}
          className="mt-8"
        >
          <div className="grid items-center gap-8 md:grid-cols-2">
            <div>
              <h3 className="text-heading font-semibold">
                {step.name}
                {step.comingSoon ? <ComingSoonBadge /> : null}
              </h3>
              <p className="mt-3 max-w-md text-muted">{step.description}</p>
            </div>
            {step.visual}
          </div>
        </div>
      ))}
    </div>
  );
}
