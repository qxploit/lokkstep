// Pricing page. Server component that owns the plan data and metadata; the
// interactive monthly/yearly toggle lives in the PricingPlans client
// component, which receives the plans as serializable props.
import type { Metadata } from "next";
import { signInUrl } from "@/lib/site";
import { type Plan, PricingPlans } from "./pricing-plans";

export const metadata: Metadata = {
  title: "Pricing",
  description:
    "Lokkstep plans in USD: Free, Pro at $40 per seat per month, Business from $80 and Max from $200 per seat per month billed yearly. Taxes extra.",
};

// All prices are per seat, in USD. `yearlyPrice` is the per-seat monthly
// price when billed yearly, and is null when the plan has no yearly option
// (Pro is monthly only). Feature lists stay generic and mark anything that
// has not shipped yet with `comingSoon`, so the page never promises what
// does not exist.
const plans: Plan[] = [
  {
    name: "Free",
    description: "For trying Lokkstep with a small team.",
    monthlyPrice: 0,
    yearlyPrice: 0,
    yearlyTotal: 0,
    features: [
      { label: "Up to 3 seats" },
      { label: "Workspace: tasks, chat, docs, email, calendar, CRM and search" },
      { label: "AI usage included, starter limits" },
      { label: "Community support" },
    ],
  },
  {
    name: "Pro",
    description: "For small teams that want AI built into their workspace.",
    monthlyPrice: 40,
    yearlyPrice: null,
    yearlyTotal: null,
    note: "30-day free trial",
    features: [
      { label: "Everything in Free" },
      { label: "Unlimited seats" },
      { label: "AI usage included, higher limits" },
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
    features: [
      { label: "Everything in Pro" },
      { label: "AI usage included, advanced limits" },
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
    features: [
      { label: "Everything in Business" },
      { label: "AI usage included, top limits" },
      { label: "Dedicated support" },
      { label: "Branded workstation kit", comingSoon: true },
    ],
  },
];

/** Renders the pricing page with plan cards and the billing toggle. */
export default function PricingPage() {
  return (
    <main className="mx-auto w-full max-w-6xl px-6 py-16 sm:py-20">
      <div className="flex max-w-2xl flex-col gap-4">
        <h1 className="text-4xl font-semibold tracking-tight sm:text-5xl">
          Pricing that scales per seat
        </h1>
        <p className="text-lg text-muted">
          Start free, then pay per seat as your team grows. All prices are in USD, taxes extra.
        </p>
      </div>
      <PricingPlans plans={plans} signInUrl={signInUrl} />
    </main>
  );
}
