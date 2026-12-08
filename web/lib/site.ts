// Shared site constants. URLs come from public environment variables so the
// same build can point at staging or production services without code
// changes, and every page falls back to local development defaults.

/** Public base URL of this website, used for metadata, sitemap and robots. */
export const siteUrl = process.env.NEXT_PUBLIC_SITE_URL ?? "http://localhost:3003";

/** Base URL of the auth app, where visitors create an account or sign in. */
export const authUrl = process.env.NEXT_PUBLIC_AUTH_URL ?? "http://localhost:3002";

/** Sign-in page on the auth app. All calls to action link here. */
export const signInUrl = `${authUrl}/signin`;
