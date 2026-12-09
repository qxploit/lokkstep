// Root layout for the public website: shared header and footer, Keystone
// typefaces (IBM Plex Sans and Mono, both SIL OFL), default metadata (title
// template, description, favicon, Open Graph) and the global stylesheet.
// Every page renders its own <main> landmark inside.
import type { Metadata } from "next";
import { IBM_Plex_Mono, IBM_Plex_Sans } from "next/font/google";
import type { ReactNode } from "react";
import { SiteFooter } from "@/components/site-footer";
import { SiteHeader } from "@/components/site-header";
import { siteUrl } from "@/lib/site";
import "./globals.css";

// Keystone UI typeface. Loaded through next/font so the files are
// self-hosted and preloaded; the CSS variable is mapped to --lk-font-ui in
// globals.css.
const plexSans = IBM_Plex_Sans({
  subsets: ["latin"],
  weight: ["400", "500", "600", "700"],
  variable: "--font-plex-sans",
  display: "swap",
});

// Keystone monospace typeface for keycaps, domain names and identifiers.
const plexMono = IBM_Plex_Mono({
  subsets: ["latin"],
  weight: ["400", "500"],
  variable: "--font-plex-mono",
  display: "swap",
});

const siteDescription =
  "Lokkstep is the all-in-one platform to start and run a company online: workspace, native AI, company management and cloud services in one place.";

export const metadata: Metadata = {
  metadataBase: new URL(siteUrl),
  title: {
    default: "Lokkstep",
    template: "%s | Lokkstep",
  },
  description: siteDescription,
  icons: {
    icon: [{ url: "/favicon.svg", type: "image/svg+xml" }],
  },
  openGraph: {
    siteName: "Lokkstep",
    type: "website",
    url: siteUrl,
    title: "Lokkstep",
    description: siteDescription,
    images: [{ url: "/social-landscape.svg", width: 1200, height: 630 }],
  },
};

// Runs before first paint: applies the stored theme (dark by default) and
// flags that JavaScript is active, which enables scroll-reveal styles.
const themeInitScript = `(function(){var d=document.documentElement;d.classList.add("js");var t="dark";try{var s=localStorage.getItem("lokkstep-theme");if(s==="light"||s==="dark"){t=s}}catch(e){}d.dataset.theme=t})();`;

/** Wraps every page of the website in the shared <html> and <body>. */
export default function RootLayout({ children }: Readonly<{ children: ReactNode }>) {
  return (
    // suppressHydrationWarning: the inline theme script below adds the `js`
    // class and data-theme to <html> before React hydrates, on purpose.
    <html
      lang="en"
      className={`${plexSans.variable} ${plexMono.variable}`}
      suppressHydrationWarning
    >
      <body className="flex min-h-dvh flex-col antialiased">
        {/* Blocking on purpose: sets data-theme before anything paints, so the
            page never flashes the wrong theme. The script is a constant
            string defined in this file, never user input. */}
        {/* biome-ignore lint/security/noDangerouslySetInnerHtml: static inline theme script, see comment above */}
        <script dangerouslySetInnerHTML={{ __html: themeInitScript }} />
        <SiteHeader />
        <div className="flex-1">{children}</div>
        <SiteFooter />
      </body>
    </html>
  );
}
