"use client";

// Interactive plan cards. This is the only client component on the pricing
// page: it owns the monthly/yearly toggle state and re-renders the plan
// prices. The comparison table and the FAQ stay server-rendered.
import { useState } from "react";
import { ComingSoonBadge } from "@/components/coming-soon-badge";

/** A single line in a plan's feature list. */
export type PlanFeature = {
  label: string;
  /** True when the feature is announced but not shipped yet. */
  comingSoon?: boolean;
};

/** A pricing plan. All prices are per seat, in USD. */
export type Plan = {
  name: string;
  description: string;
  /** Per-seat monthly price on monthly billing. */
  monthlyPrice: number;
  /** Per-seat monthly price when billed yearly, or null when the plan has no yearly option. */
  yearlyPrice: number | null;
  /** Total per-seat price per year on yearly billing, or null when unavailable. */
  yearlyTotal: number | null;
  /** Optional note shown under the price, such as a free trial. */
  note?: string;
  /** Label of the call to action button. */
  cta: string;
  /** Draws the card with the amber outline. */
  highlighted?: boolean;
  features: PlanFeature[];
};

type BillingPeriod = "monthly" | "yearly";

/** Formats a USD amount without decimals, since all prices are whole dollars. */
function formatUsd(amount: number): string {
  return `$${amount.toLocaleString("en-US")}`;
}

/** Per-seat yearly saving of yearly billing over twelve monthly payments. */
function yearlySaving(plan: Plan): number {
  return plan.yearlyTotal === null ? 0 : plan.monthlyPrice * 12 - plan.yearlyTotal;
}

/** Check mark for included features, on the Keystone icon grid. */
function CheckIcon() {
  return (
    <svg
      aria-hidden="true"
      viewBox="0 0 24 24"
      width={16}
      height={16}
      fill="none"
      stroke="currentColor"
      strokeWidth="2"
      strokeLinecap="square"
      className="mt-0.5 shrink-0 text-action"
    >
      <path d="M5 13l4 4 10-11" />
    </svg>
  );
}

/** Renders the billing toggle and the grid of plan cards. */
export function PricingPlans({ plans, signInUrl }: { plans: Plan[]; signInUrl: string }) {
  const [period, setPeriod] = useState<BillingPeriod>("monthly");
  const bestSaving = Math.max(...plans.map(yearlySaving));

  return (
    <div className="mt-10">
      {/* Billing period toggle: two pressed-state buttons in one fieldset. */}
      <div className="flex flex-wrap items-center gap-3">
        <fieldset className="inline-flex rounded-medium border border-border bg-surface p-1">
          <legend className="sr-only">Billing period</legend>
          {(["monthly", "yearly"] as const).map((value) => (
            <button
              key={value}
              type="button"
              aria-pressed={period === value}
              onClick={() => setPeriod(value)}
              className={`rounded-small px-4 py-2 text-label font-medium transition-colors duration-90 ${
                period === value ? "bg-action text-on-action" : "text-muted hover:text-text"
              }`}
            >
              {value === "monthly" ? "Monthly" : "Yearly"}
            </button>
          ))}
        </fieldset>
        <p className="text-label text-muted">
          Billed yearly, save up to{" "}
          <span className="font-medium text-success">{formatUsd(bestSaving)} per seat per year</span>
        </p>
      </div>

      {/* One live region, so screen readers hear the switch once, not per card. */}
      <p aria-live="polite" className="sr-only">
        {period === "monthly" ? "Showing monthly prices" : "Showing yearly prices"}
      </p>

      {/* Plan cards */}
      <ul className="mt-8 grid gap-6 md:grid-cols-2 xl:grid-cols-4">
        {plans.map((plan) => {
          // Plans without a yearly option keep their monthly price.
          const useYearly = period === "yearly" && plan.yearlyPrice !== null;
          const price = useYearly ? (plan.yearlyPrice as number) : plan.monthlyPrice;
          const saving = yearlySaving(plan);
          return (
            <li
              key={plan.name}
              className={`relative flex flex-col rounded-large border bg-surface p-6 shadow-raised ${
                plan.highlighted ? "border-action" : "border-border"
              }`}
            >
              <h2 className="text-heading font-semibold">{plan.name}</h2>
              <p className="mt-1 min-h-10 text-label text-muted">{plan.description}</p>
              <p className="mt-5 flex items-baseline gap-1.5">
                <span className="text-title font-bold tracking-tight">{formatUsd(price)}</span>
                <span className="text-label text-muted">per seat per month</span>
              </p>
              <p className="mt-1 min-h-10 text-label text-muted">
                {plan.monthlyPrice === 0
                  ? "Free for everyone"
                  : plan.yearlyPrice === null
                    ? "Monthly billing only"
                    : useYearly
                      ? `${formatUsd(plan.yearlyTotal as number)} per seat, billed yearly`
                      : `Billed monthly, or ${formatUsd(plan.yearlyPrice)} billed yearly`}
              </p>
              <p className="mt-1 min-h-5 text-label">
                {useYearly && saving > 0 ? (
                  <span className="text-success">{`You save ${formatUsd(saving)} per seat per year`}</span>
                ) : plan.note ? (
                  <span className="text-action">{plan.note}</span>
                ) : null}
              </p>
              <a
                href={signInUrl}
                className={`mt-6 rounded-medium px-4 py-2.5 text-center font-medium transition-opacity duration-90 ${
                  plan.highlighted
                    ? "bg-action text-on-action hover:opacity-90"
                    : "border border-border hover:border-action"
                }`}
              >
                {plan.cta}
              </a>
              <ul className="mt-6 flex flex-1 flex-col gap-2.5 border-t border-border pt-6 text-label">
                {plan.features.map((feature) => (
                  <li key={feature.label} className="flex items-start gap-2">
                    <CheckIcon />
                    <span>
                      {feature.label}
                      {feature.comingSoon ? <ComingSoonBadge /> : null}
                    </span>
                  </li>
                ))}
              </ul>
            </li>
          );
        })}
      </ul>
    </div>
  );
}
