// Shared site header: text logo, main navigation and the sign-in call to
// action. Server component; the sign-in link points at the auth app.
import Link from "next/link";
import { signInUrl } from "@/lib/site";

const navItems = [
  { href: "/features", label: "Features" },
  { href: "/pricing", label: "Pricing" },
  { href: "/about", label: "About" },
];

/** Renders the banner landmark shown at the top of every page. */
export function SiteHeader() {
  return (
    <header className="border-b border-line">
      <div className="mx-auto flex w-full max-w-6xl flex-wrap items-center justify-between gap-x-8 gap-y-3 px-6 py-4">
        <Link href="/" className="text-lg font-semibold tracking-tight">
          Lokkstep
        </Link>
        <nav aria-label="Main">
          <ul className="flex flex-wrap items-center gap-x-6 gap-y-2 text-sm">
            {navItems.map((item) => (
              <li key={item.href}>
                <Link href={item.href} className="text-muted hover:text-ink">
                  {item.label}
                </Link>
              </li>
            ))}
            <li>
              <a
                href={signInUrl}
                className="inline-block rounded-md bg-accent px-4 py-2 font-medium text-accent-ink hover:opacity-90"
              >
                Sign in
              </a>
            </li>
          </ul>
        </nav>
      </div>
    </header>
  );
}
