// Internal test page for the 3D components (/lab/3d). Not linked from the
// navigation and excluded from search engines; used to tune the effects in
// isolation before they go on the home page.
import type { Metadata } from 'next'
import { KeystoneField } from '@/components/three-d/KeystoneField'
import { TiltCard } from '@/components/three-d/TiltCard'

export const metadata: Metadata = {
  title: '3D lab',
  robots: { index: false, follow: false },
}

export default function ThreeDLabPage() {
  return (
    <main className="relative min-h-screen overflow-hidden" style={{ background: '#171513' }}>
      <div className="absolute inset-0">
        <KeystoneField />
      </div>
      <div className="relative mx-auto flex max-w-5xl flex-col items-center gap-10 px-6 pt-28 pb-24 text-center">
        <h1 className="text-5xl font-semibold tracking-tight" style={{ color: '#FAF4EA' }}>
          Everything your company runs on.
        </h1>
        <TiltCard className="w-full">
          <div className="flex h-[420px] w-full" style={{ background: '#211E1B', border: '1px solid #37312B' }}>
            <div className="w-56 p-4 text-left text-sm" style={{ background: '#171513', color: '#C3B7A9' }}>
              <p style={{ color: '#FAF4EA' }}>Lokkstep</p>
              <p className="mt-6">Home</p>
              <p className="mt-2">Tasks</p>
              <p className="mt-2">Chat</p>
              <p className="mt-2">Assistant</p>
            </div>
            <div className="flex-1 p-6 text-left text-sm" style={{ color: '#C3B7A9' }}>
              <p style={{ color: '#FAF4EA' }}>Launch plan</p>
              <p className="mt-4">Product mock for tuning the tilt effect.</p>
            </div>
          </div>
        </TiltCard>
      </div>
    </main>
  )
}
