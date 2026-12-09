// Pricing page. Server component that owns the plan data, the comparison
// table and the FAQ; the interactive monthly/yearly toggle lives in the
// PricingPlans client component, which receives the plans as props.
import type { Metadata } from "next";
import { ComingSoonBadge } from "@/components/coming-soon-badge";
import { signInUrl } from "@/lib/site";
import { type Plan, PricingPlans } from "./pricing-plans";

export const metadata: Metadata = {
  title: "Pricing",
  description:
    "Lokkstep plans in USD: Free, Pro at $40 per seat per month, Business from $80 and Max from $200 per seat per month billed yearly. Taxes extra.",
};

// All prices are per seat, in USD. `yearlyPrice` is the per-seat monthly
// price when billed yearly, and is null when the plan has no yearly option
// (Pro is monthly only). Anything that has not shipped yet is marked with
// `comingSoon`, so the page never promises what does not exist.
const plans: Plan[] = [
  {
    name: "Free",
    description: "For trying Lokkstep with a small team.",
    monthlyPrice: 0,
    yearlyPrice: 0,
    yearlyTotal: 0,
    cta: "Start free",
    features: [
      { label: "Up to 3 seats" },
      { label: "AI assistant, starter limits" },
      { label: "Workspace: tasks, chat, docs, email, calendar, CRM and search", comingSoon: true },
      { label: "Community support" },
    ],
  },
  {
    name: "Pro",
    description: "For small teams that want AI built into their work.",
    monthlyPrice: 40,
    yearlyPrice: null,
    yearlyTotal: null,
    note: "30-day free trial",
    cta: "Start your free trial",
    highlighted: true,
    features: [
      { label: "Everything in Free" },
      { label: "Unlimited seats" },
      { label: "AI assistant, higher limits" },
      { label: "Standard support" },
      { label: "Lokkstep Cloud services", comingSoon: true },
    ],
  },
  {
    name: "Business",
    description: "For growing companies that want management built in.",
    monthlyPrice: 90,
    yearlyPrice: 80,
    yearlyTotal: 960,
    cta: "Choose Business",
    features: [
      { label: "Everything in Pro" },
      { label: "AI assistant, advanced limits" },
      { label: "Priority support" },
      { label: "Company HR and payroll", comingSoon: true },
      { label: "Directory and access roles", comingSoon: true },
    ],
  },
  {
    name: "Max",
    description: "For companies that want the full platform, hardware included.",
    monthlyPrice: 220,
    yearlyPrice: 200,
    yearlyTotal: 2400,
    cta: "Choose Max",
    features: [
      { label: "Everything in Business" },
      { label: "AI assistant, top limits" },
      { label: "Dedicated support" },
      { label: "Branded workstation kit", comingSoon: true },
    ],
  },
];

// Comparison table. A cell is either a short text, true (included), false
// (not included) or "soon" (included once the module ships).
type Cell = string | boolean | "soon";
const comparisonGroups: { title: string; rows: { feature: string; cells: [Cell, Cell, Cell, Cell] }[] }[] = [
  {
    title: "Plan",
    rows: [
      { feature: "Seats", cells: ["Up to 3", "Unlimited", "Unlimited", "Unlimited"] },
      { feature: "Billing", cells: ["Free", "Monthly", "Monthly or yearly", "Monthly or yearly"] },
      { feature: "Free trial", cells: [false, "30 days", false, false] },
      { feature: "Support", cells: ["Community", "Standard", "Priority", "Dedicated"] },
    ],
  },
  {
    title: "AI",
    rows: [
      { feature: "AI assistant", cells: [true, true, true, true] },
      { feature: "Monthly AI usage limits", cells: ["Starter", "Higher", "Advanced", "Top"] },
      { feature: "On-device AI in the desktop app", cells: [true, true, true, true] },
    ],
  },
  {
    title: "Workspace and company",
    rows: [
      { feature: "Tasks, chat, docs, email, calendar, CRM and search", cells: ["soon", "soon", "soon", "soon"] },
      { feature: "HR and payroll", cells: [false, false, "soon", "soon"] },
      { feature: "Directory and access roles", cells: [false, false, "soon", "soon"] },
    ],
  },
  {
    title: "Cloud and hardware",
    rows: [
      { feature: "Lokkstep Cloud services", cells: [false, "soon", "soon", "soon"] },
      { feature: "Branded workstation kit", cells: [false, false, false, "soon"] },
    ],
  },
];

// Frequently asked questions. Native <details> elements give an accessible
// accordion (keyboard, screen readers, no JavaScript) for free.
const faqs = [
  {
    question: "What does per seat mean?",
    answer:
      "A seat is one person in your workspace. You pay for each active member, and you can add or remove seats as the team changes.",
  },
  {
    question: "How does the Pro free trial work?",
    answer:
      "Your first Pro subscription starts with a 30-day free trial. Pro is billed monthly only, and you can cancel any time from the billing portal.",
  },
  {
    question: "How much do I save with yearly billing?",
    answer:
      "Business costs $80 per seat per month billed yearly instead of $90 monthly, a saving of $120 per seat per year. Max costs $200 instead of $220, a saving of $240 per seat per year.",
  },
  {
    question: "Are taxes included?",
    answer:
      "No. All prices are in USD and exclude taxes. Applicable sales tax, VAT or GST is calculated at checkout based on your billing address.",
  },
  {
    question: "What does Coming soon mean on a plan?",
    answer:
      "It marks a module that is announced but not available yet. It joins your plan when it ships, and the price you see here is for what exists today.",
  },
  {
    question: "Can I change plans later?",
    answer:
      "Yes. Change your plan or your number of seats any time from the billing portal as your company grows.",
  },
];

/** Renders one comparison cell as text or an accessible mark. */
function ComparisonCell({ value }: { value: Cell }) {
  if (value === true) {
    return (
      <>
        <svg aria-hidden="true" viewBox="0 0 24 24" width={16} height={16} fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="square" className="mx-auto text-action">
          <path d="M5 13l4 4 10-11" />
        </svg>
        <span className="sr-only">Included</span>
      </>
    );
  }
  if (value === false) {
    return (
      <>
        <span aria-hidden="true" className="text-muted">
          -
        </span>
        <span className="sr-only">Not included</span>
      </>
    );
  }
  if (value === "soon") {
    return <span className="text-caption text-muted">Coming soon</span>;
  }
  return <span>{value}</span>;
}

/** Renders the pricing page: plans, comparison table and FAQ. */
export default function PricingPage() {
  return (
    <main className="mx-auto w-full max-w-6xl px-6 py-16 sm:py-20">
      <div className="flex max-w-2xl flex-col gap-4">
        <p className="font-mono text-caption font-medium uppercase tracking-wider text-action">Pricing</p>
        <h1 className="text-title font-bold tracking-tight sm:text-display">
          Simple pricing per seat
        </h1>
        <p className="text-lg text-muted">
          Start free, then pay per seat as your team grows. All prices are in USD, taxes extra.
        </p>
      </div>

      <PricingPlans plans={plans} signInUrl={signInUrl} />

      {/* Comparison table */}
      <section aria-labelledby="compare-heading" className="mt-24">
        <h2 id="compare-heading" className="text-title font-semibold tracking-tight">
          Compare plans
        </h2>
        {/* Scrolls sideways on narrow screens instead of squeezing columns.
            `relative` keeps the sr-only labels inside the scroll box. */}
        <div className="relative mt-8 overflow-x-auto rounded-large border border-border">
          <table className="w-full min-w-[40rem] border-collapse text-label">
            <caption className="sr-only">Features included in each Lokkstep plan</caption>
            <thead className="bg-surface">
              <tr>
                <th scope="col" className="px-4 py-3 text-left font-medium text-muted">
                  Feature
                </th>
                {plans.map((plan) => (
                  <th key={plan.name} scope="col" className="px-4 py-3 text-center font-semibold">
                    {plan.name}
                  </th>
                ))}
              </tr>
            </thead>
            {comparisonGroups.map((group) => (
              <tbody key={group.title}>
                <tr className="border-t border-border bg-surface/50">
                  <th scope="colgroup" colSpan={5} className="px-4 py-2 text-left font-mono text-caption font-medium uppercase tracking-wider text-action">
                    {group.title}
                  </th>
                </tr>
                {group.rows.map((row) => (
                  <tr key={row.feature} className="border-t border-border">
                    <th scope="row" className="px-4 py-3 text-left font-normal text-text">
                      {row.feature}
                    </th>
                    {row.cells.map((cell, index) => (
                      <td key={plans[index].name} className="px-4 py-3 text-center text-muted">
                        <ComparisonCell value={cell} />
                      </td>
                    ))}
                  </tr>
                ))}
              </tbody>
            ))}
          </table>
        </div>
      </section>

      {/* FAQ */}
      <section aria-labelledby="faq-heading" className="mt-24 grid gap-10 lg:grid-cols-[1fr_2fr]">
        <div>
          <h2 id="faq-heading" className="text-title font-semibold tracking-tight">
            Questions and answers
          </h2>
          <p className="mt-3 text-muted">
            Prices are in USD and do not include taxes. AI usage limits reset monthly.
          </p>
        </div>
        <div className="flex flex-col divide-y divide-border rounded-large border border-border bg-surface">
          {faqs.map((faq) => (
            <details key={faq.question} className="group px-5">
              <summary className="flex cursor-pointer list-none items-center justify-between gap-4 py-4 font-medium [&::-webkit-details-marker]:hidden">
                {faq.question}
                <svg aria-hidden="true" viewBox="0 0 24 24" width={16} height={16} fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="square" className="shrink-0 text-muted transition-transform duration-90 group-open:rotate-45">
                  <path d="M12 5v14M5 12h14" />
                </svg>
              </summary>
              <p className="pb-5 text-label text-muted">{faq.answer}</p>
            </details>
          ))}
        </div>
      </section>

      <p className="mt-16 text-label text-muted">
        Modules marked <ComingSoonBadge /> are not available yet and join your plan when they ship.
      </p>
    </main>
  );
}
