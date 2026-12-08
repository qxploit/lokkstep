// Root layout for the authentication front: document language, default
// metadata and the global stylesheet.
import type { Metadata } from 'next'
import type { ReactNode } from 'react'
import './globals.css'

export const metadata: Metadata = {
  title: 'Sign in to Lokkstep',
  description: 'Sign in to your Lokkstep account.',
  // Sign-in pages have nothing to offer search engines.
  robots: { index: false, follow: false },
}

/** Wraps every page of the authentication front in <html> and <body>. */
export default function RootLayout({ children }: Readonly<{ children: ReactNode }>) {
  return (
    <html lang="en">
      <body className="min-h-dvh antialiased">{children}</body>
    </html>
  )
}
