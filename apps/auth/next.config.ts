// Next.js configuration for the authentication front (@lokkstep/auth).
import path from 'node:path'
import type { NextConfig } from 'next'

const nextConfig: NextConfig = {
  // The repository root holds the single Bun lockfile and the hoisted
  // node_modules. Pointing Turbopack there stops Next.js from guessing the
  // workspace root and lets it resolve hoisted packages.
  turbopack: {
    root: path.join(import.meta.dirname, '..', '..'),
  },
  // Do not advertise the framework in response headers.
  poweredByHeader: false,
}

export default nextConfig
