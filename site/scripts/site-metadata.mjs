// One source for the facts that describe the site to crawlers and social clients.
// astro.config.mjs, the authored layout, robots.txt, llms.txt, and the build gate all
// read them from here so a published build cannot disagree with itself.

export const siteName = "Wizzy";

export const siteDescription =
  "Readable systems programming with compiler-checked authority.";

export const socialImageAlt =
  "Wizzy: readable systems programming. Experimental, pre-0.1, source-only.";

export const socialImageWidth = 1200;
export const socialImageHeight = 630;

// Publication is gated on the launch-readiness record, so indexing is opt-in. Until
// SITE_PUBLIC is set, every page carries a noindex directive and robots.txt refuses
// crawlers, which keeps preview and staging deploys out of search results.
export function sitePublic(env = process.env) {
  return env.SITE_PUBLIC === "1" || env.SITE_PUBLIC === "true";
}

// Major social crawlers do not render SVG previews. An unpublished build keeps the
// vector card for local inspection; a published build requires the raster one.
export function socialCard(indexable) {
  return indexable
    ? { file: "social-card.png", type: "image/png" }
    : { file: "social-card.svg", type: "image/svg+xml" };
}
