// One source for what the site tells crawlers and social clients.

export const siteName = "Wizzy";

export const siteDescription =
  "Readable systems programming with compiler-checked authority.";

export const socialImageAlt =
  "Wizzy: readable systems programming. Experimental, pre-0.1, source-only.";

export const socialImageWidth = 1200;
export const socialImageHeight = 630;

// `--wiz-paper` in src/styles/tokens.css, for the browser chrome.
export const themeColor = { light: "#fffaf0", dark: "#100d15" };

export function sitePublic(env = process.env) {
  const value = env.SITE_PUBLIC ?? "";
  if (value === "" || value === "0") return false;
  if (value === "1") return true;
  throw new Error(
    `SITE_PUBLIC must be unset, 0, or 1, not ${JSON.stringify(value)}`,
  );
}

// Major social crawlers do not render SVG previews.
export function socialCard(indexable) {
  return indexable
    ? { file: "social-card.png", type: "image/png" }
    : { file: "social-card.svg", type: "image/svg+xml" };
}
