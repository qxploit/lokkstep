// Home page of the public website. Server component: static markup only,
// no client JavaScript is shipped for it.
import Link from "next/link";
import { ComingSoonBadge } from "@/components/coming-soon-badge";
import { signInUrl } from "@/lib/site";

// The four product pillars. `comingSoon` marks pillars that are announced
// but not shipped yet, so the copy never promises what does not exist.
const pillars = [
  {
    name: "Workspace",
    comingSoon: false,
    description:
      "Tasks, chat, docs, email, calendar, CRM and search in one shared workspace, so nothing about your work lives in a silo.",
  },
  {
    name: "AI",
    comingSoon: false,
    description:
      "Native AI that runs on your own hardware, on Apple Silicon, NVIDIA, AMD and mobile, or in the cloud when you want more power.",
  },
  {
    name: "Company",
    comingSoon: true,
    description:
      "HR, payroll, a company directory and access roles, built into the same place your team already works.",
  },
  {
    name: "Cloud",
    comingSoon: true,
    description:
      "Incorporation, domains, professional email, app deployment, databases and cloud PCs, without stitching together vendors.",
  },
];

// The journey from an idea to a running company, in order.
const journeySteps = [
  { name: "Incorporate", description: "Form your company in a few guided steps." },
  { name: "Get a domain", description: "Register a domain that matches your name." },
  { name: "Set up email", description: "Give the team professional addresses on your domain." },
  { name: "Deploy", description: "Ship your app with managed hosting and databases." },
  { name: "Get paid", description: "Invoice customers and receive payments." },
  { name: "Manage", description: "Run tasks, chat, docs, HR and payroll in one workspace." },
];

/** Renders the landing page: hero, product pillars, journey and calls to action. */
export default function HomePage() {
  return (
    <main>
      {/* Hero */}
      <section className="mx-auto flex w-full max-w-6xl flex-col gap-6 px-6 py-20 sm:py-28">
        <h1 className="max-w-3xl text-4xl font-semibold tracking-tight sm:text-6xl">
          The all-in-one platform to start and run a company online
        </h1>
        <p className="max-w-2xl text-lg text-muted">
          Lokkstep brings your workspace, AI, company management and cloud together, so a team of
          one or one hundred can move faster in a single place.
        </p>
        <div className="flex flex-wrap items-center gap-4">
          <a
            href={signInUrl}
            className="rounded-md bg-accent px-5 py-3 font-medium text-accent-ink hover:opacity-90"
          >
            Get started
          </a>
          <Link
            href="/pricing"
            className="rounded-md border border-line px-5 py-3 font-medium hover:border-accent"
          >
            See pricing
          </Link>
        </div>
      </section>

      {/* Product pillars */}
      <section aria-labelledby="pillars-heading" className="border-t border-line">
        <div className="mx-auto w-full max-w-6xl px-6 py-16">
          <h2 id="pillars-heading" className="text-2xl font-semibold tracking-tight sm:text-3xl">
            Everything your company needs
          </h2>
          <ul className="mt-8 grid gap-6 sm:grid-cols-2">
            {pillars.map((pillar) => (
              <li key={pillar.name} className="rounded-lg border border-line bg-raised p-6">
                <h3 className="text-lg font-semibold">
                  {pillar.name}
                  {pillar.comingSoon ? <ComingSoonBadge /> : null}
                </h3>
                <p className="mt-2 text-muted">{pillar.description}</p>
              </li>
            ))}
          </ul>
          <p className="mt-6 text-sm text-muted">
            Later: a branded workstation kit with a mini PC, screen, keyboard, mouse and badge
            reader, ready to run Lokkstep out of the box.
          </p>
        </div>
      </section>

      {/* Journey */}
      <section aria-labelledby="journey-heading" className="border-t border-line">
        <div className="mx-auto w-full max-w-6xl px-6 py-16">
          <h2 id="journey-heading" className="text-2xl font-semibold tracking-tight sm:text-3xl">
            From idea to company in one place
          </h2>
          <p className="mt-3 max-w-2xl text-muted">
            Incorporation and other cloud services are coming soon. The workspace is available
            today.
          </p>
          <ol className="mt-8 grid gap-6 sm:grid-cols-2 lg:grid-cols-3">
            {journeySteps.map((step, index) => (
              <li key={step.name} className="rounded-lg border border-line bg-raised p-6">
                <p className="text-sm font-medium text-accent">{`Step ${index + 1}`}</p>
                <h3 className="mt-1 text-lg font-semibold">{step.name}</h3>
                <p className="mt-2 text-muted">{step.description}</p>
              </li>
            ))}
          </ol>
        </div>
      </section>

      {/* Closing call to action */}
      <section aria-labelledby="cta-heading" className="border-t border-line">
        <div className="mx-auto flex w-full max-w-6xl flex-col items-start gap-6 px-6 py-16">
          <h2 id="cta-heading" className="text-2xl font-semibold tracking-tight sm:text-3xl">
            Start building your company today
          </h2>
          <p className="max-w-2xl text-muted">
            Create your workspace in minutes and grow into the full platform as it ships.
          </p>
          <div className="flex flex-wrap items-center gap-4">
            <a
              href={signInUrl}
              className="rounded-md bg-accent px-5 py-3 font-medium text-accent-ink hover:opacity-90"
            >
              Get started
            </a>
            <Link
              href="/pricing"
              className="rounded-md border border-line px-5 py-3 font-medium hover:border-accent"
            >
              See pricing
            </Link>
          </div>
        </div>
      </section>
    </main>
  );
}
