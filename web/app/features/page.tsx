// Features page: one section per product pillar, plus a short roadmap note
// for the workstation kit. Server component, static markup only.
import type { Metadata } from "next";
import { ComingSoonBadge } from "@/components/coming-soon-badge";
import { signInUrl } from "@/lib/site";

export const metadata: Metadata = {
  title: "Features",
  description:
    "Explore Lokkstep: a company workspace with tasks, chat, docs, email, calendar, CRM and search, native AI on your own hardware or in the cloud, company management and cloud services.",
};

// One section per product pillar. `comingSoon` keeps the page honest about
// what has not shipped yet.
const sections = [
  {
    id: "workspace",
    name: "Workspace",
    comingSoon: false,
    intro:
      "Your team's work in one place, so nobody has to hunt across tools to find a decision, a file or a customer.",
    features: [
      { label: "Tasks: plan and track work with your team" },
      { label: "Chat: fast conversations tied to the work" },
      { label: "Docs: write and share documents together" },
      { label: "Email: a professional inbox for the company" },
      { label: "Calendar: schedule across the whole team" },
      { label: "CRM: keep customers and deals in view" },
      { label: "Search: find anything across the workspace" },
    ],
  },
  {
    id: "ai",
    name: "AI",
    comingSoon: false,
    intro:
      "Native AI built into the platform. Run it on your own hardware for privacy and speed, or in the cloud when you need more power.",
    features: [
      { label: "On-device AI on Apple Silicon" },
      { label: "On-device AI on NVIDIA and AMD hardware" },
      { label: "On-device AI on mobile" },
      { label: "Cloud AI for the heaviest workloads" },
      { label: "Your data stays on your hardware with on-device AI" },
    ],
  },
  {
    id: "company",
    name: "Company",
    comingSoon: true,
    intro:
      "Run the company itself where the team already works, instead of in separate back-office tools.",
    features: [
      { label: "HR: onboarding, time off and employee records" },
      { label: "Payroll: pay the team on time, every time" },
      { label: "Directory: everyone and their role, always current" },
      { label: "Access roles: control who can see and do what" },
    ],
  },
  {
    id: "cloud",
    name: "Cloud",
    comingSoon: true,
    intro:
      "The services a new company needs, handled inside Lokkstep so you can go from idea to running business in one place.",
    features: [
      { label: "Incorporation: form your company in guided steps" },
      { label: "Domains: register and manage your name" },
      { label: "Professional email on your own domain" },
      { label: "App deployment: ship your product with one flow" },
      { label: "Databases: managed data for your apps" },
      { label: "Cloud PCs: a full desktop, anywhere" },
    ],
  },
];

/** Renders the features page with one anchored section per pillar. */
export default function FeaturesPage() {
  return (
    <main className="mx-auto w-full max-w-6xl px-6 py-16 sm:py-20">
      <div className="flex max-w-2xl flex-col gap-4">
        <h1 className="text-4xl font-semibold tracking-tight sm:text-5xl">Features</h1>
        <p className="text-lg text-muted">
          Four pillars, one platform: the workspace, native AI, company management and cloud
          services.
        </p>
      </div>

      {sections.map((section) => (
        <section
          key={section.id}
          id={section.id}
          aria-labelledby={`${section.id}-heading`}
          className="mt-16 border-t border-line pt-12"
        >
          <h2
            id={`${section.id}-heading`}
            className="text-2xl font-semibold tracking-tight sm:text-3xl"
          >
            {section.name}
            {section.comingSoon ? <ComingSoonBadge /> : null}
          </h2>
          <p className="mt-3 max-w-2xl text-muted">{section.intro}</p>
          <ul className="mt-6 grid gap-3 sm:grid-cols-2">
            {section.features.map((feature) => (
              <li
                key={feature.label}
                className="rounded-lg border border-line bg-raised px-4 py-3 text-sm"
              >
                {feature.label}
              </li>
            ))}
          </ul>
        </section>
      ))}

      {/* Roadmap note for the hardware kit. */}
      <section aria-labelledby="workstation-heading" className="mt-16 border-t border-line pt-12">
        <h2
          id="workstation-heading"
          className="text-2xl font-semibold tracking-tight sm:text-3xl"
        >
          Workstation kit
          <ComingSoonBadge />
        </h2>
        <p className="mt-3 max-w-2xl text-muted">
          Later, a branded workstation kit will ship with a mini PC, screen, keyboard, mouse and
          badge reader, so a new hire can sit down and start working from day one.
        </p>
      </section>

      <div className="mt-16 flex flex-wrap items-center gap-4">
        <a
          href={signInUrl}
          className="rounded-md bg-accent px-5 py-3 font-medium text-accent-ink hover:opacity-90"
        >
          Get started
        </a>
      </div>
    </main>
  );
}
