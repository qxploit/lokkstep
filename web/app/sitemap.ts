// XML sitemap for search engines, listing every public page of the website.
import type { MetadataRoute } from "next";
import { siteUrl } from "@/lib/site";

const routes = ["", "/features", "/pricing", "/about"];

/** Builds the sitemap entries from the static list of public routes. */
export default function sitemap(): MetadataRoute.Sitemap {
  return routes.map((route) => ({
    url: `${siteUrl}${route}`,
    lastModified: new Date("2026-12-08"),
  }));
}
