"use client";

// Interactive pricing table. This is the only client component on the
// pricing page: it owns the monthly/yearly toggle state and re-renders the
// plan prices. Everything else on the page stays server-rendered.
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
  features: PlanFeature[];
};

type BillingPeriod = "monthly" | "yearly";

const billingOptions: { value: BillingPeriod; label: string }[] = [
  { value: "monthly", label: "Monthly" },
  { value: "yearly", label: "Yearly" },
];

/** Formats a USD amount without decimals, since all prices are whole dollars. */
function formatUsd(amount: number): string {
  return `$${amount.toLocaleString("en-US")}`;
}

/** Renders the billing toggle and the grid of plan cards. */
export function PricingPlans({ plans, signInUrl }: { plans: Plan[]; signInUrl: string }) {
  const [period, setPeriod] = useState<BillingPeriod>("monthly");

  return (
    <div className="mt-10">
      {/* Billing period toggle */}
      <div
        role="group"
        aria-label="Billing period"
        className="inline-flex rounded-md border border-line bg-raised p-1"
      >
        {billingOptions.map((option) => (
          <button
            key={option.value}
            type="button"
            aria-pressed={period === option.value}
            onClick={() => setPeriod(option.value)}
            className={`rounded px-4 py-2 text-sm font-medium ${
              period === option.value ? "bg-accent text-accent-ink" : "text-muted hover:text-ink"
            }`}
          >
            {option.label}
          </button>
        ))}
      </div>

      {/* Plan cards */}
      <ul className="mt-8 grid gap-6 md:grid-cols-2 xl:grid-cols-4">
        {plans.map((plan) => {
          // Fall back to the monthly price for plans without a yearly option.
          const useYearly = period === "yearly" && plan.yearlyPrice !== null;
          const price = useYearly ? (plan.yearlyPrice as number) : plan.monthlyPrice;
          return (
            <li
              key={plan.name}
              className="flex flex-col rounded-lg border border-line bg-raised p-6"
            >
              <h2 className="text-lg font-semibold">{plan.name}</h2>
              <p className="mt-1 text-sm text-muted">{plan.description}</p>
              <p className="mt-4 text-3xl font-semibold tracking-tight">
                {formatUsd(price)}
                <span className="text-base font-normal text-muted"> per seat per month</span>
              </p>
              <p className="mt-1 text-sm text-muted">
                {useYearly && plan.yearlyTotal !== null
                  ? `${formatUsd(plan.yearlyTotal)} per seat per year, billed yearly`
                  : plan.monthlyPrice === 0
                    ? "Free for everyone"
                    : plan.yearlyPrice === null
                      ? "Monthly billing only"
                      : "Billed monthly"}
              </p>
              {plan.note ? <p className="mt-1 text-sm text-accent">{plan.note}</p> : null}
              <ul className="mt-6 flex flex-1 flex-col gap-2 text-sm">
                {plan.features.map((feature) => (
                  <li key={feature.label} className="flex items-start gap-2">
                    <span aria-hidden="true" className="mt-1 text-accent">
                      ✓
                    </span>
                    <span>
                      {feature.label}
                      {feature.comingSoon ? <ComingSoonBadge /> : null}
                    </span>
                  </li>
                ))}
              </ul>
              <a
                href={signInUrl}
                className="mt-6 rounded-md border border-line px-4 py-2 text-center font-medium hover:border-accent"
              >
                Get started
              </a>
            </li>
          );
        })}
      </ul>

      <p className="mt-8 text-sm text-muted">
        Prices are in USD and do not include taxes. AI usage limits reset monthly.
      </p>
    </div>
  );
}
