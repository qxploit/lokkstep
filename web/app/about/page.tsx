// About page: a short, honest story of what Lokkstep is and why it exists.
// Server component, static markup only.
import type { Metadata } from "next";
import { signInUrl } from "@/lib/site";

export const metadata: Metadata = {
  title: "About",
  description:
    "Lokkstep is the all-in-one platform to start and run a company online, built by Lokkstep, Inc.",
};

/** Renders the about page. */
export default function AboutPage() {
  return (
    <main className="mx-auto w-full max-w-3xl px-6 py-16 sm:py-20">
      <h1 className="text-title font-bold tracking-tight sm:text-display">About Lokkstep</h1>
      <div className="mt-6 flex flex-col gap-4 text-muted">
        <p>
          Starting a company online means stitching together a dozen tools: one for tasks, one for
          chat, one for email, another for payroll, another for hosting. Every seam costs time,
          money and focus.
        </p>
        <p>
          Lokkstep is one platform for the whole journey. A workspace with tasks, chat, docs,
          email, calendar, CRM and search. Native AI that runs on your own hardware or in the
          cloud. Company management for HR, payroll, directory and access roles. And cloud
          services to incorporate, get a domain, set up email and deploy your product.
        </p>
        <p>
          We are building it in the open order it should be used: the workspace first, the rest as
          it ships. What exists today is marked as available, and what is still coming is marked
          as coming soon.
        </p>
      </div>
      <div className="mt-10">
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
