// Shared site footer: brand blurb, grouped secondary navigation and the
// legal line. Server component; the copyright year is fixed to the launch
// year on purpose.
import Link from "next/link";
import { Logo } from "@/components/logo";
import { signInUrl } from "@/lib/site";

type FooterLink = { label: string; href: string; external?: boolean };

// Link groups. Anchors point at home page sections; `external` links go to
// the auth app, so they use a plain <a> instead of client-side navigation.
const footerGroups: { title: string; links: FooterLink[] }[] = [
  {
    title: "Product",
    links: [
      { label: "Features", href: "/features" },
      { label: "Pricing", href: "/pricing" },
      { label: "Cloud desktops", href: "/#cloud-desktops" },
      { label: "Workstation kit", href: "/#workstation" },
    ],
  },
  {
    title: "Company",
    links: [{ label: "About", href: "/about" }],
  },
  {
    title: "Account",
    links: [
      { label: "Sign in", href: signInUrl, external: true },
      { label: "Get started", href: signInUrl, external: true },
    ],
  },
];

/** Renders the contentinfo landmark shown at the bottom of every page. */
export function SiteFooter() {
  return (
    <footer className="border-t border-border bg-surface/40">
      <div className="mx-auto grid w-full max-w-6xl gap-10 px-6 py-14 md:grid-cols-[1.4fr_1fr_1fr_1fr]">
        <div className="flex flex-col gap-4">
          {/* 24 px tall keeps the lockup above the 116 px minimum width. */}
          <Logo height={24} />
          <p className="max-w-xs text-label text-muted">
            The all-in-one platform to start and run a company online.
          </p>
        </div>
        <nav aria-label="Footer" className="grid grid-cols-2 gap-10 sm:grid-cols-3 md:col-span-3">
          {footerGroups.map((group) => (
            <div key={group.title}>
              <h2 className="font-mono text-caption font-medium uppercase tracking-wider text-muted">
                {group.title}
              </h2>
              <ul className="mt-4 flex flex-col gap-3 text-label">
                {group.links.map((link) => (
                  <li key={link.label}>
                    {link.external ? (
                      <a href={link.href} className="text-text/80 transition-colors duration-90 hover:text-action">
                        {link.label}
                      </a>
                    ) : (
                      <Link href={link.href} className="text-text/80 transition-colors duration-90 hover:text-action">
                        {link.label}
                      </Link>
                    )}
                  </li>
                ))}
              </ul>
            </div>
          ))}
        </nav>
      </div>
      <div className="border-t border-border">
        <div className="mx-auto flex w-full max-w-6xl flex-wrap items-center justify-between gap-4 px-6 py-6 text-caption text-muted">
          <p>© 2026 Lokkstep, Inc. All rights reserved.</p>
          <p>Prices in USD, taxes extra. Modules marked Coming soon are not available yet.</p>
        </div>
      </div>
    </footer>
  );
}
