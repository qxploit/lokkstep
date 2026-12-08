// Root layout for the public website: sets the document language, the
// default page metadata and loads the global stylesheet once.
import type { Metadata } from "next";
import type { ReactNode } from "react";
import "./globals.css";

export const metadata: Metadata = {
  title: "Lokkstep",
  description: "Lokkstep keeps your work in step across desktop, mobile and the web.",
};

/** Wraps every page of the website in the shared <html> and <body>. */
export default function RootLayout({ children }: Readonly<{ children: ReactNode }>) {
  return (
    <html lang="en">
      <body className="min-h-dvh antialiased">{children}</body>
    </html>
  );
}
