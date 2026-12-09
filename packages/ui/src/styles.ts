export const focusRing =
  'focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-focus'
export const hoverMotion =
  'motion-safe:transition-colors motion-safe:duration-(--lk-duration-fast) motion-safe:ease-standard'
export const buttonBase = `inline-flex shrink-0 cursor-pointer items-center justify-center gap-2 whitespace-nowrap rounded-medium font-semibold text-label disabled:pointer-events-none disabled:opacity-50 ${focusRing} ${hoverMotion}`
export const fieldBase = `w-full rounded-medium border border-border bg-canvas px-3 py-2 text-body text-text placeholder:text-muted disabled:opacity-50 aria-invalid:border-danger ${focusRing}`
export const overlayBase =
  'z-50 rounded-large border border-border bg-raised text-text shadow-overlay'
export const menuItem =
  'flex min-h-8 cursor-default items-center justify-between gap-3 rounded-small px-2.5 py-1.5 text-label outline-none data-[highlighted]:bg-surface data-[highlighted]:text-action data-[disabled]:opacity-50'
