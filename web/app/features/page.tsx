// Features page: one section per product pillar, plus a short roadmap note
// for the workstation kit. Server component, static markup only.
import type { Metadata } from "next";
import { ComingSoonBadge } from "@/components/coming-soon-badge";
import { type PillarIconName, PillarIcon } from "@/components/pillar-icon";
import { signInUrl } from "@/lib/site";

export const metadata: Metadata = {
  title: "Features",
  description:
    "Explore Lokkstep: a company workspace with tasks, chat, docs, email, calendar, CRM and search, native AI on your own hardware or in the cloud, company management and cloud services.",
};

// One section per product pillar. `comingSoon` keeps the page honest about
// what has not shipped yet.
const sections: {
  id: string;
  name: string;
  icon: PillarIconName;
  comingSoon: boolean;
  intro: string;
  features: { label: string; comingSoon?: boolean }[];
}[] = [
  {
    id: "workspace",
    name: "Workspace",
    icon: "workspace",
    comingSoon: true,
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
    icon: "ai",
    comingSoon: false,
    intro:
      "Native AI built into the platform. Run it on your own hardware for privacy and speed, or in the cloud when you need more power.",
    features: [
      { label: "AI assistant with cloud models for the heaviest workloads" },
      { label: "On-device AI in the desktop app, on the CPU or the GPU" },
      { label: "GPU support for Apple Silicon, NVIDIA and AMD hardware" },
      { label: "On-device AI on mobile", comingSoon: true },
      { label: "Your data stays on your hardware with on-device AI" },
    ],
  },
  {
    id: "company",
    name: "Company",
    icon: "directory",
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
    icon: "cloud",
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
        <h1 className="text-title font-bold tracking-tight sm:text-display">Features</h1>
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
          className="mt-16 border-t border-border pt-12"
        >
          <div className="flex items-center gap-3">
            <PillarIcon name={section.icon} />
            <h2 id={`${section.id}-heading`} className="text-title font-semibold tracking-tight">
              {section.name}
              {section.comingSoon ? <ComingSoonBadge /> : null}
            </h2>
          </div>
          <p className="mt-3 max-w-2xl text-muted">{section.intro}</p>
          <ul className="mt-6 grid gap-3 sm:grid-cols-2">
            {section.features.map((feature) => (
              <li
                key={feature.label}
                className="rounded-medium border border-border bg-surface px-4 py-3 text-sm"
              >
                {feature.label}
                {feature.comingSoon ? <ComingSoonBadge /> : null}
              </li>
            ))}
          </ul>
        </section>
      ))}

      {/* Roadmap note for the hardware kit. */}
      <section aria-labelledby="workstation-heading" className="mt-16 border-t border-border pt-12">
        <h2 id="workstation-heading" className="text-title font-semibold tracking-tight">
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
          className="rounded-medium bg-action px-5 py-3 font-medium text-on-action hover:opacity-90"
        >
          Get started
        </a>
      </div>
    </main>
  );
}
