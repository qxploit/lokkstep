'use client'

// TiltCard: wraps content (for example the product screenshot mock) in a
// card that tilts in 3D toward the pointer, with a soft light sheen that
// follows it. It gives depth to flat product visuals without any 3D library.
//
// The tilt is limited (a few degrees), eased with a CSS transition, reset
// when the pointer leaves, and disabled entirely for users who prefer reduced
// motion or on touch-only devices (no hover).

import { type ReactNode, useRef } from 'react'

type TiltCardProps = {
  children: ReactNode
  /** Maximum tilt in degrees on each axis. */
  maxTiltDegrees?: number
  className?: string
}

export function TiltCard({ children, maxTiltDegrees = 6, className }: TiltCardProps) {
  const cardRef = useRef<HTMLDivElement>(null)

  /** True when tilting would be unwelcome or impossible. */
  const tiltDisabled = () =>
    typeof window === 'undefined' ||
    window.matchMedia('(prefers-reduced-motion: reduce)').matches ||
    !window.matchMedia('(hover: hover)').matches

  const onPointerMove = (event: React.PointerEvent<HTMLDivElement>) => {
    const card = cardRef.current
    if (!card || tiltDisabled()) return
    const rect = card.getBoundingClientRect()
    // Pointer position inside the card, in [-0.5, 0.5].
    const x = (event.clientX - rect.left) / rect.width - 0.5
    const y = (event.clientY - rect.top) / rect.height - 0.5
    card.style.setProperty('--tilt-x', `${(-y * maxTiltDegrees * 2).toFixed(2)}deg`)
    card.style.setProperty('--tilt-y', `${(x * maxTiltDegrees * 2).toFixed(2)}deg`)
    card.style.setProperty('--sheen-x', `${((x + 0.5) * 100).toFixed(1)}%`)
    card.style.setProperty('--sheen-y', `${((y + 0.5) * 100).toFixed(1)}%`)
  }

  const onPointerLeave = () => {
    const card = cardRef.current
    if (!card) return
    card.style.setProperty('--tilt-x', '0deg')
    card.style.setProperty('--tilt-y', '0deg')
  }

  return (
    <div style={{ perspective: '1400px' }} className={className}>
      <div
        ref={cardRef}
        onPointerMove={onPointerMove}
        onPointerLeave={onPointerLeave}
        className="relative overflow-hidden rounded-large shadow-overlay"
        style={{
          transform: 'rotateX(var(--tilt-x, 0deg)) rotateY(var(--tilt-y, 0deg))',
          transformStyle: 'preserve-3d',
          transition: 'transform var(--lk-duration-slow, 240ms) var(--lk-ease, ease-out)',
          willChange: 'transform',
        }}
      >
        {children}
        {/* Light sheen that follows the pointer, purely decorative. */}
        <div
          aria-hidden="true"
          className="pointer-events-none absolute inset-0"
          style={{
            background:
              'radial-gradient(600px circle at var(--sheen-x, 50%) var(--sheen-y, 0%), rgb(255 192 106 / 0.10), transparent 40%)',
          }}
        />
      </div>
    </div>
  )
}
