// Keystone product icons for the four pillars, inlined from
// brand/keystone/icons so they inherit the theme text color through
// currentColor (24 x 24 grid, 1.5-unit stroke, square caps, bevel joins).
// Each icon sits next to a visible pillar name, so it is decorative and
// hidden from assistive technology.

const iconPaths = {
  workspace: "M3 5l2-2h16v16l-2 2H3zM3 9h18M9 9v12",
  ai: "m12 3 2.5 6.5L21 12l-6.5 2.5L12 21l-2.5-6.5L3 12l6.5-2.5zM18 4v4m-2-2h4",
  directory: "m5 5 2-2h13v16l-2 2H5zm0 2H3m2 5H3m2 5H3m14-8a3 3 0 1 0-6 0 3 3 0 0 0 6 0zm1 8v-2l-2-2h-4l-2 2v2",
  cloud: "M7 18a4 4 0 0 1 0-8 5 5 0 0 1 9.5-1A4.5 4.5 0 0 1 17 18zm5 0v-6m-2 2 2-2 2 2",
} as const;

export type PillarIconName = keyof typeof iconPaths;

/** Renders a decorative Keystone product icon at the given size in px. */
export function PillarIcon({ name, size = 24 }: { name: PillarIconName; size?: number }) {
  return (
    <svg
      aria-hidden="true"
      viewBox="0 0 24 24"
      width={size}
      height={size}
      className="text-action"
    >
      <path
        d={iconPaths[name]}
        fill="none"
        stroke="currentColor"
        strokeWidth="1.5"
        strokeLinecap="square"
        strokeLinejoin="bevel"
      />
    </svg>
  );
}
