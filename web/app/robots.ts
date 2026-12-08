// robots.txt for the website: allow all crawlers and point them at the
// sitemap. Served by Next.js at /robots.txt.
import type { MetadataRoute } from "next";
import { siteUrl } from "@/lib/site";

/** Builds the robots rules for all user agents. */
export default function robots(): MetadataRoute.Robots {
  return {
    rules: { userAgent: "*", allow: "/" },
    sitemap: `${siteUrl}/sitemap.xml`,
  };
}
