// Home page of the public website. Server component: the page itself is
// static markup; only the small interactive islands (3D backdrop, tilt card,
// command palette, AI answer, journey tabs, scroll reveal) ship JavaScript.
import Link from "next/link";
import type { ReactNode } from "react";
import { AiAnswerDemo } from "@/components/ai-answer-demo";
import { AppPreview } from "@/components/app-preview";
import { ComingSoonBadge } from "@/components/coming-soon-badge";
import { JourneyTabs } from "@/components/journey-tabs";
import { KeyCombo } from "@/components/kbd";
import { DeployLogVisual, KanbanVisual, RolesMatrixVisual } from "@/components/pillar-visuals";
import { type PillarIconName, PillarIcon } from "@/components/pillar-icon";
import { Reveal } from "@/components/reveal";
import { KeystoneField } from "@/components/three-d/KeystoneField";
import { TiltCard } from "@/components/three-d/TiltCard";
import { signInUrl } from "@/lib/site";

/* ------------------------------------------------------------------------
   Shared building blocks
   --------------------------------------------------------------------- */

/** Small mono label above a section heading. */
function Eyebrow({ children }: { children: ReactNode }) {
  return <p className="font-mono text-caption font-medium uppercase tracking-wider text-action">{children}</p>;
}

/** Primary and secondary calls to action, used in the hero and the final band. */
function CallsToAction() {
  return (
    <div className="flex flex-wrap items-center gap-3">
      <a
        href={signInUrl}
        className="rounded-medium bg-action px-5 py-3 font-medium text-on-action shadow-raised transition-opacity duration-90 hover:opacity-90"
      >
        Get started free
      </a>
      <Link
        href="/pricing"
        className="rounded-medium border border-border bg-surface/60 px-5 py-3 font-medium transition-colors duration-90 hover:border-action"
      >
        See pricing
      </Link>
    </div>
  );
}

type BentoTileProps = {
  icon: PillarIconName;
  name: string;
  comingSoon: boolean;
  description: string;
  className?: string;
  children: ReactNode;
};

/** One tile of the pillars bento: title, honest status, copy and a live visual. */
function BentoTile({ icon, name, comingSoon, description, className, children }: BentoTileProps) {
  return (
    <li
      className={`flex flex-col gap-5 rounded-large border border-border bg-surface p-6 shadow-raised ${className ?? ""}`}
    >
      <div>
        <div className="flex items-center gap-3">
          <PillarIcon name={icon} />
          <h3 className="text-heading font-semibold">
            {name}
            {comingSoon ? <ComingSoonBadge /> : null}
          </h3>
        </div>
        <p className="mt-2 max-w-xl text-muted">{description}</p>
      </div>
      <div className="mt-auto">{children}</div>
    </li>
  );
}

/* ------------------------------------------------------------------------
   Content
   --------------------------------------------------------------------- */

// Cloud desktops: announced, not shipped. Mac machines are offered to
// developers only (build and test work), never as general office desktops.
const cloudDesktops = [
  {
    name: "Windows desktops for teams",
    description:
      "A full Windows desktop for every teammate, streamed to any screen and managed from the company directory.",
  },
  {
    name: "Mac machines for developers",
    description:
      "Remote Mac machines reserved for development: build, sign and test your apps without buying the hardware.",
  },
  {
    name: "Linux desktops",
    description:
      "Lightweight Linux desktops for engineering and operations work, ready in minutes and easy to throw away.",
  },
];

// The workstation kit pieces, drawn from the Keystone hardware illustrations.
// Each floats on its own slow rhythm (duration in seconds) so the layers
// drift out of phase; reduced motion keeps them still.
const workstationPieces = [
  { name: "Screen", description: "A clean display that boots straight into Lokkstep." },
  { name: "Mini PC", description: "A quiet, small computer that runs the desktop app and on-device AI." },
  { name: "Keyboard and mouse", description: "A compact keyboard and a mouse that match the rest of the kit." },
  { name: "Badge reader", description: "Tap your badge to sign in, so shared desks stay personal." },
];

// Shortcuts planned for the workspace. Shown as the intended set, with the
// section marked "Coming soon" because the workspace has not shipped yet.
const shortcuts = [
  { keys: ["Ctrl", "K"], action: "Find anything: tasks, docs, people and commands" },
  { keys: ["C"], action: "Create a task where you are" },
  { keys: ["G", "I"], action: "Open your inbox: press G, then I" },
  { keys: ["Ctrl", "Enter"], action: "Send or save without reaching for the mouse" },
  { keys: ["?"], action: "Show every shortcut on the current screen" },
];

// Security and privacy, stated as it is today. `status` says plainly
// whether each point exists now or is still coming.
const securityPoints: { title: string; available: boolean; description: string }[] = [
  {
    title: "On-device AI",
    available: true,
    description:
      "The desktop app can run AI models on your own computer. When you choose a local model, your prompts and answers stay on your device.",
  },
  {
    title: "Secure sign-in",
    available: true,
    description:
      "Sign-in uses OAuth 2.0 with PKCE. Session tokens live in cookies that page scripts cannot read, and the server verifies every request.",
  },
  {
    title: "Roles on every workspace",
    available: true,
    description:
      "Owner, admin and member roles, checked on the server for every action. A workspace always keeps at least one owner.",
  },
  {
    title: "Encryption in transit",
    available: true,
    description: "Lokkstep services are served over HTTPS, so data moving between you and us is encrypted.",
  },
  {
    title: "Audit log",
    available: false,
    description: "A searchable record of who did what and when across your workspace.",
  },
  {
    title: "Fine-grained access roles",
    available: false,
    description: "Custom roles per team and per module, managed from the company directory.",
  },
];

/** Renders the landing page. */
export default function HomePage() {
  return (
    <main>
      {/* Hero ------------------------------------------------------------ */}
      <section aria-labelledby="hero-heading" className="relative isolate overflow-hidden">
        {/* WebGL point terrain behind everything, faded at the bottom so the
            next section starts on a calm canvas. Decorative. */}
        <div
          aria-hidden="true"
          className="absolute inset-0 -z-10 opacity-70 [mask-image:linear-gradient(to_bottom,black_45%,transparent)]"
        >
          <KeystoneField />
        </div>
        <div aria-hidden="true" className="hero-glow absolute inset-0 -z-10" />

        <div className="mx-auto grid w-full max-w-6xl items-center gap-12 px-6 pt-16 pb-20 sm:pt-24 sm:pb-28 lg:grid-cols-[1fr_1.1fr]">
          <div className="flex flex-col gap-6">
            <p className="inline-flex w-fit items-center gap-2 rounded-full border border-border bg-surface/70 px-3 py-1 text-caption text-muted backdrop-blur-sm">
              <span className="h-1.5 w-1.5 rounded-full bg-action" />
              Workspace, AI, company and cloud
            </p>
            <h1 id="hero-heading" className="text-title font-bold tracking-tight sm:text-display">
              Start and run your company from one place
            </h1>
            <p className="max-w-xl text-lg text-muted">
              Lokkstep brings your workspace, native AI, company management and cloud services
              together, so a team of one or one hundred can move faster without stitching tools
              together.
            </p>
            <CallsToAction />
            <p className="max-w-xl text-label text-muted">
              Available today: accounts, billing and the AI assistant. The workspace, company and
              cloud modules are coming soon.
            </p>
          </div>

          <div className="min-w-0">
            <TiltCard maxTiltDegrees={5}>
              <AppPreview />
            </TiltCard>
            <p className="mt-3 text-center text-caption text-muted">
              Preview of the workspace in development.
            </p>
          </div>
        </div>
      </section>

      {/* Pillars bento --------------------------------------------------- */}
      <section aria-labelledby="pillars-heading" className="border-t border-border">
        <Reveal className="mx-auto w-full max-w-6xl px-6 py-20">
          <Eyebrow>The platform</Eyebrow>
          <h2 id="pillars-heading" className="mt-2 text-title font-semibold tracking-tight">
            Everything your company runs on
          </h2>
          <p className="mt-3 max-w-2xl text-muted">
            Four pillars that share one account, one directory and one bill.
          </p>
          <ul className="mt-10 grid gap-6 lg:grid-cols-3">
            <BentoTile
              icon="workspace"
              name="Workspace"
              comingSoon
              description="Tasks, chat, docs, email, calendar, CRM and search in one shared place, so nothing about your work lives in a silo."
              className="lg:col-span-2"
            >
              <KanbanVisual />
            </BentoTile>
            <BentoTile
              icon="ai"
              name="Native AI"
              comingSoon={false}
              description="An assistant built in. Run models on your own computer with the desktop app, or in the cloud when you need more power."
            >
              <AiAnswerDemo />
            </BentoTile>
            <BentoTile
              icon="directory"
              name="Company"
              comingSoon
              description="HR, payroll, a company directory and access roles, next to the work itself."
            >
              <RolesMatrixVisual />
            </BentoTile>
            <BentoTile
              icon="cloud"
              name="Cloud"
              comingSoon
              description="Incorporation, domains, professional email, app hosting, databases and cloud desktops, without juggling vendors."
              className="lg:col-span-2"
            >
              <DeployLogVisual />
            </BentoTile>
          </ul>
        </Reveal>
      </section>

      {/* Journey --------------------------------------------------------- */}
      <section aria-labelledby="journey-heading" className="border-t border-border bg-surface/40">
        <Reveal className="mx-auto w-full max-w-6xl px-6 py-20">
          <Eyebrow>The journey</Eyebrow>
          <h2 id="journey-heading" className="mt-2 text-title font-semibold tracking-tight">
            From idea to company in one place
          </h2>
          <p className="mt-3 max-w-2xl text-muted">
            Six steps, one account. Each step says plainly whether it is ready today.
          </p>
          <JourneyTabs />
        </Reveal>
      </section>

      {/* Cloud desktops -------------------------------------------------- */}
      <section id="cloud-desktops" aria-labelledby="desktops-heading" className="border-t border-border">
        <Reveal className="mx-auto grid w-full max-w-6xl items-center gap-12 px-6 py-20 lg:grid-cols-2">
          <div>
            <Eyebrow>Cloud desktops</Eyebrow>
            <h2 id="desktops-heading" className="mt-2 text-title font-semibold tracking-tight">
              A computer for every teammate, in the cloud
              <ComingSoonBadge />
            </h2>
            <p className="mt-3 max-w-xl text-muted">
              Give people the machine their work needs, on any screen they already own, and manage
              it all from the same place you manage the team.
            </p>
            <ul className="mt-8 flex flex-col gap-4">
              {cloudDesktops.map((desktop) => (
                <li key={desktop.name} className="rounded-large border border-border bg-surface p-5">
                  <h3 className="font-semibold">
                    {desktop.name}
                    <ComingSoonBadge />
                  </h3>
                  <p className="mt-1 text-label text-muted">{desktop.description}</p>
                </li>
              ))}
            </ul>
          </div>

          {/* Streamed desktop mock: a window, a taskbar and a gliding pointer. */}
          <div
            aria-hidden="true"
            className="relative overflow-hidden rounded-large border border-border bg-canvas shadow-overlay"
          >
            <div className="flex items-center gap-2 border-b border-border bg-raised px-4 py-2.5">
              <span className="h-2.5 w-2.5 rounded-full bg-neutral-6" />
              <span className="h-2.5 w-2.5 rounded-full bg-neutral-6" />
              <span className="h-2.5 w-2.5 rounded-full bg-neutral-6" />
              <span className="ml-3 truncate font-mono text-caption text-muted">desktop-maya</span>
              <span className="ml-auto inline-flex items-center gap-1.5 text-caption text-muted">
                <span
                  className="animate-live h-1.5 w-1.5 rounded-full bg-success"
                  style={{ animation: "live-pulse 2s ease-in-out infinite" }}
                />
                Streaming
              </span>
            </div>
            <div className="relative h-64 bg-[radial-gradient(circle_at_30%_20%,color-mix(in_srgb,var(--lk-action)_18%,transparent),transparent_60%)] sm:h-72">
              <div className="absolute top-6 left-6 w-3/5 rounded-medium border border-border bg-surface p-3 shadow-raised">
                <p className="font-mono text-caption text-muted">quarterly-plan.xlsx</p>
                <div className="mt-3 grid grid-cols-4 gap-1.5">
                  {Array.from({ length: 12 }, (_, cell) => cell).map((cell) => (
                    <span key={cell} className={`h-3 rounded-small ${cell % 5 === 0 ? "bg-action/60" : "bg-neutral-5"}`} />
                  ))}
                </div>
              </div>
              <div className="absolute right-6 bottom-14 w-2/5 rounded-medium border border-border bg-surface p-3 shadow-raised">
                <p className="font-mono text-caption text-muted">terminal</p>
                <p className="mt-2 font-mono text-caption text-success">build passed</p>
              </div>
              {/* Pointer */}
              <svg
                aria-hidden="true"
                viewBox="0 0 24 24"
                width={20}
                height={20}
                className="animate-desktop-pointer absolute top-16 left-24 text-text drop-shadow"
                style={{ animation: "desktop-pointer 9s var(--lk-ease) infinite" }}
              >
                <path d="M5 3l14 8-6 1.5L10 19z" fill="currentColor" stroke="var(--lk-canvas)" strokeWidth="1.5" strokeLinejoin="bevel" />
              </svg>
              {/* Taskbar */}
              <div className="absolute inset-x-0 bottom-0 flex items-center gap-2 border-t border-border bg-raised/90 px-4 py-2">
                <span className="h-4 w-4 rounded-small bg-action" />
                <span className="h-4 w-4 rounded-small bg-neutral-6" />
                <span className="h-4 w-4 rounded-small bg-neutral-6" />
                <span className="h-4 w-4 rounded-small bg-neutral-6" />
                <span className="ml-auto font-mono text-caption text-muted">09:41</span>
              </div>
            </div>
          </div>
        </Reveal>
      </section>

      {/* Workstation kit ------------------------------------------------- */}
      <section id="workstation" aria-labelledby="workstation-heading" className="border-t border-border bg-surface/40">
        <Reveal className="mx-auto grid w-full max-w-6xl items-center gap-12 px-6 py-20 lg:grid-cols-[1.1fr_1fr]">
          {/* Hardware composition from the Keystone illustrations. Decorative:
              the list next to it names every piece. */}
          <div aria-hidden="true" className="relative mx-auto aspect-[4/3] w-full max-w-xl">
            {/* biome-ignore lint/performance/noImgElement: static brand SVG from public/, no optimization needed */}
            <img
              src="/hardware/monitor.svg"
              alt=""
              width={920}
              height={650}
              className="animate-float absolute top-0 left-[12%] w-[76%]"
              style={{ animation: "float-drift 7s ease-in-out infinite" }}
            />
            {/* biome-ignore lint/performance/noImgElement: static brand SVG from public/, no optimization needed */}
            <img
              src="/hardware/mini-pc-three-quarter.svg"
              alt=""
              width={860}
              height={540}
              className="animate-float absolute bottom-[14%] left-0 w-[34%]"
              style={{ animation: "float-drift 9s ease-in-out -2s infinite" }}
            />
            {/* biome-ignore lint/performance/noImgElement: static brand SVG from public/, no optimization needed */}
            <img
              src="/hardware/keyboard.svg"
              alt=""
              width={900}
              height={365}
              className="animate-float absolute bottom-0 left-[22%] w-[52%]"
              style={{ animation: "float-drift 8s ease-in-out -4s infinite" }}
            />
            {/* biome-ignore lint/performance/noImgElement: static brand SVG from public/, no optimization needed */}
            <img
              src="/hardware/mouse.svg"
              alt=""
              width={420}
              height={540}
              className="animate-float absolute right-[8%] bottom-[2%] w-[11%]"
              style={{ animation: "float-drift 10s ease-in-out -1s infinite" }}
            />
            {/* biome-ignore lint/performance/noImgElement: static brand SVG from public/, no optimization needed */}
            <img
              src="/hardware/badge-front.svg"
              alt=""
              width={856}
              height={540}
              className="animate-float absolute top-[46%] right-0 w-[24%]"
              style={{ animation: "float-drift 11s ease-in-out -6s infinite" }}
            />
          </div>

          <div>
            <Eyebrow>Workstation kit</Eyebrow>
            <h2 id="workstation-heading" className="mt-2 text-title font-semibold tracking-tight">
              A desk that is ready on day one
              <ComingSoonBadge />
            </h2>
            <p className="mt-3 max-w-xl text-muted">
              A branded kit that arrives set up for Lokkstep. Plug it in, tap a badge and start
              working. Planned for the Max plan.
            </p>
            <ul className="mt-8 grid gap-4 sm:grid-cols-2">
              {workstationPieces.map((piece) => (
                <li key={piece.name} className="rounded-large border border-border bg-surface p-5">
                  <h3 className="font-semibold">{piece.name}</h3>
                  <p className="mt-1 text-label text-muted">{piece.description}</p>
                </li>
              ))}
            </ul>
          </div>
        </Reveal>
      </section>

      {/* Keyboard first -------------------------------------------------- */}
      <section aria-labelledby="keyboard-heading" className="border-t border-border">
        <Reveal className="mx-auto grid w-full max-w-6xl items-start gap-12 px-6 py-20 lg:grid-cols-2">
          <div>
            <Eyebrow>Keyboard first</Eyebrow>
            <h2 id="keyboard-heading" className="mt-2 text-title font-semibold tracking-tight">
              Fast hands, no hunting
              <ComingSoonBadge />
            </h2>
            <p className="mt-3 max-w-xl text-muted">
              The workspace is designed so every common action has a shortcut, and one command
              palette reaches everything else. On a Mac, Cmd takes the place of Ctrl.
            </p>
          </div>
          <dl className="flex flex-col divide-y divide-border rounded-large border border-border bg-surface">
            {shortcuts.map((shortcut) => (
              <div key={shortcut.action} className="flex flex-wrap items-center justify-between gap-3 px-5 py-4">
                <dt className="text-label text-text">{shortcut.action}</dt>
                <dd>
                  <KeyCombo keys={shortcut.keys} />
                </dd>
              </div>
            ))}
          </dl>
        </Reveal>
      </section>

      {/* Security and privacy ------------------------------------------- */}
      <section aria-labelledby="security-heading" className="border-t border-border bg-surface/40">
        <Reveal className="mx-auto w-full max-w-6xl px-6 py-20">
          <Eyebrow>Security and privacy</Eyebrow>
          <h2 id="security-heading" className="mt-2 text-title font-semibold tracking-tight">
            Your company data, handled with care
          </h2>
          <p className="mt-3 max-w-2xl text-muted">
            What protects you today, and what is still on the way. No fine print.
          </p>
          <ul className="mt-10 grid gap-6 sm:grid-cols-2 lg:grid-cols-3">
            {securityPoints.map((point) => (
              <li key={point.title} className="rounded-large border border-border bg-surface p-6 shadow-raised">
                <h3 className="font-semibold">
                  {point.title}
                  {point.available ? (
                    <span className="ml-2 inline-block rounded-full border border-border px-2 py-0.5 align-middle text-caption font-medium text-success">
                      Available
                    </span>
                  ) : (
                    <ComingSoonBadge />
                  )}
                </h3>
                <p className="mt-2 text-label text-muted">{point.description}</p>
              </li>
            ))}
          </ul>
        </Reveal>
      </section>

      {/* Final call to action ------------------------------------------- */}
      <section aria-labelledby="cta-heading" className="border-t border-border">
        <div className="mx-auto w-full max-w-6xl px-6 py-20">
          <div className="relative isolate overflow-hidden rounded-extra-large border border-border bg-raised px-6 py-14 text-center shadow-overlay sm:px-12">
            <div aria-hidden="true" className="hero-glow absolute inset-0 -z-10" />
            <h2 id="cta-heading" className="mx-auto max-w-2xl text-title font-semibold tracking-tight">
              Start building your company today
            </h2>
            <p className="mx-auto mt-3 max-w-xl text-muted">
              Create your account in minutes, start free, and grow into the full platform as each
              module ships.
            </p>
            <div className="mt-8 flex justify-center">
              <CallsToAction />
            </div>
          </div>
        </div>
      </section>
    </main>
  );
}
