// Shared site footer: content info and secondary navigation. Server
// component; the copyright year is fixed to the launch year on purpose.
import Link from "next/link";
import { signInUrl } from "@/lib/site";

const footerLinks = [
  { href: "/features", label: "Features" },
  { href: "/pricing", label: "Pricing" },
  { href: "/about", label: "About" },
];

/** Renders the contentinfo landmark shown at the bottom of every page. */
export function SiteFooter() {
  return (
    <footer className="border-t border-line">
      <div className="mx-auto flex w-full max-w-6xl flex-wrap items-center justify-between gap-x-8 gap-y-3 px-6 py-8 text-sm">
        <p className="text-muted">© 2026 Lokkstep, Inc.</p>
        <nav aria-label="Footer">
          <ul className="flex flex-wrap items-center gap-x-6 gap-y-2">
            {footerLinks.map((link) => (
              <li key={link.href}>
                <Link href={link.href} className="text-muted hover:text-ink">
                  {link.label}
                </Link>
              </li>
            ))}
            <li>
              <a href={signInUrl} className="text-muted hover:text-ink">
                Sign in
              </a>
            </li>
          </ul>
        </nav>
      </div>
    </footer>
  );
}
