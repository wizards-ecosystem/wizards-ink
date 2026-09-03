// One source for what the site tells crawlers and social clients, so a published
// build cannot disagree with itself.

export const siteName = "Wizzy";

export const siteDescription =
  "Readable systems programming with compiler-checked authority.";

export const socialImageAlt =
  "Wizzy: readable systems programming. Experimental, pre-0.1, source-only.";

export const socialImageWidth = 1200;
export const socialImageHeight = 630;

// Publication is gated on launch readiness, so indexing is opt-in and a preview
// deploy stays out of search until someone says otherwise.
export function sitePublic(env = process.env) {
  return env.SITE_PUBLIC === "1" || env.SITE_PUBLIC === "true";
}

// Major social crawlers do not render SVG previews.
export function socialCard(indexable) {
  return indexable
    ? { file: "social-card.png", type: "image/png" }
    : { file: "social-card.svg", type: "image/svg+xml" };
}
