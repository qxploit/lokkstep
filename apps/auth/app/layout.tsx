// Root layout for the authentication front: document language, Keystone
// typefaces (IBM Plex Sans and Mono, both SIL OFL), default metadata and the
// global stylesheet.
import type { Metadata } from 'next'
import { IBM_Plex_Mono, IBM_Plex_Sans } from 'next/font/google'
import type { ReactNode } from 'react'
import './globals.css'

// Keystone UI typeface, self-hosted through next/font and mapped to
// --lk-font-ui in globals.css.
const plexSans = IBM_Plex_Sans({
  subsets: ['latin'],
  weight: ['400', '500', '600', '700'],
  variable: '--font-plex-sans',
  display: 'swap',
})

// Keystone monospace typeface, mapped to --lk-font-mono in globals.css.
const plexMono = IBM_Plex_Mono({
  subsets: ['latin'],
  weight: ['400', '500'],
  variable: '--font-plex-mono',
  display: 'swap',
})

export const metadata: Metadata = {
  title: 'Sign in to Lokkstep',
  description: 'Sign in to your Lokkstep account.',
  icons: {
    icon: [{ url: '/favicon.svg', type: 'image/svg+xml' }],
  },
  // Sign-in pages have nothing to offer search engines.
  robots: { index: false, follow: false },
}

/** Wraps every page of the authentication front in <html> and <body>. */
export default function RootLayout({ children }: Readonly<{ children: ReactNode }>) {
  return (
    <html lang="en" className={`${plexSans.variable} ${plexMono.variable}`}>
      <body className="min-h-dvh antialiased">{children}</body>
    </html>
  )
}
