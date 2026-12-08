// Root layout for the public website: shared header and footer, default
// metadata (title template, description, Open Graph) and the global
// stylesheet. Every page renders its own <main> landmark inside.
import type { Metadata } from "next";
import type { ReactNode } from "react";
import { SiteFooter } from "@/components/site-footer";
import { SiteHeader } from "@/components/site-header";
import { siteUrl } from "@/lib/site";
import "./globals.css";

const siteDescription =
  "Lokkstep is the all-in-one platform to start and run a company online: workspace, native AI, company management and cloud services in one place.";

export const metadata: Metadata = {
  metadataBase: new URL(siteUrl),
  title: {
    default: "Lokkstep",
    template: "%s | Lokkstep",
  },
  description: siteDescription,
  openGraph: {
    siteName: "Lokkstep",
    type: "website",
    url: siteUrl,
    title: "Lokkstep",
    description: siteDescription,
  },
};

/** Wraps every page of the website in the shared <html> and <body>. */
export default function RootLayout({ children }: Readonly<{ children: ReactNode }>) {
  return (
    <html lang="en">
      <body className="flex min-h-dvh flex-col antialiased">
        <SiteHeader />
        <div className="flex-1">{children}</div>
        <SiteFooter />
      </body>
    </html>
  );
}
