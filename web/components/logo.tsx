// Keystone lockup. Both artworks render and CSS shows the one matching the
// active theme (see .theme-art-* in globals.css), so the swap follows the
// site's dark default and the header toggle without any JavaScript here. The
// wordmark is outlined in the artwork, so no webfont is needed for the logo.
type LogoProps = {
  /** Rendered height in px; the lockup keeps its 174:34 ratio. The brand
      guide requires the lockup to stay at 116 px wide or larger. */
  height?: number;
  className?: string;
};

/** Renders the primary Lokkstep lockup for the current theme. */
export function Logo({ height = 28, className }: LogoProps) {
  const width = Math.round((height * 174) / 34);
  const shared = { width, height, className };
  return (
    <>
      {/* Dark field artwork is the default, matching the dark default theme.
          Only one of the two is visible, so alt text lives on both. */}
      {/* biome-ignore lint/performance/noImgElement: static brand SVG from public/, no optimization needed */}
      <img src="/logo-dark.svg" alt="Lokkstep" {...shared} className={`theme-art-dark ${className ?? ""}`} />
      {/* biome-ignore lint/performance/noImgElement: static brand SVG from public/, no optimization needed */}
      <img src="/logo-light.svg" alt="Lokkstep" {...shared} className={`theme-art-light ${className ?? ""}`} />
    </>
  );
}
