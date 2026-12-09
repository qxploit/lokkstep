// Shared site header: Keystone lockup, main navigation, theme toggle and the
// sign-in call to action. The header itself is a server component; only the
// theme toggle ships client JavaScript.
import Link from "next/link";
import { Logo } from "@/components/logo";
import { ThemeToggle } from "@/components/theme-toggle";
import { signInUrl } from "@/lib/site";

const navItems = [
  { href: "/features", label: "Features" },
  { href: "/pricing", label: "Pricing" },
  { href: "/about", label: "About" },
];

/** Renders the banner landmark shown at the top of every page. */
export function SiteHeader() {
  return (
    // Sticky with a blurred canvas so content scrolling under it stays hinted
    // at, and keyboard focus never disappears behind the bar.
    <header className="sticky top-0 z-40 border-b border-border bg-canvas/85 backdrop-blur-md">
      <div className="mx-auto flex w-full max-w-6xl flex-wrap items-center justify-between gap-x-8 gap-y-3 px-6 py-4">
        <Link href="/" aria-label="Lokkstep home" className="inline-flex items-center">
          <Logo />
        </Link>
        <nav aria-label="Main">
          <ul className="flex flex-wrap items-center gap-x-6 gap-y-2 text-label">
            {navItems.map((item) => (
              <li key={item.href}>
                <Link
                  href={item.href}
                  className="text-muted transition-colors duration-90 hover:text-text"
                >
                  {item.label}
                </Link>
              </li>
            ))}
            <li>
              <ThemeToggle />
            </li>
            <li>
              <a
                href={signInUrl}
                className="inline-block rounded-medium bg-action px-4 py-2 font-medium text-on-action transition-opacity duration-90 hover:opacity-90"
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
