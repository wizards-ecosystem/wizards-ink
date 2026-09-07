// One source for what the site tells crawlers and social clients.

import {
  versionPattern,
  languagePattern,
  commitPattern,
} from "./snapshot-manifest.mjs";

export const siteName = "Wizzy";

export const siteDescription =
  "An experimental language for backend and userland software whose compiler checks value semantics, structured concurrency, and program authority.";

export const socialImageAlt =
  "Wizzy: technical leverage, compiler-carried. Experimental, pre-0.1, source-only.";

export const socialImageWidth = 1200;
export const socialImageHeight = 630;

// `--wiz-paper` in src/styles/tokens.css, for the browser chrome.
export const themeColor = { light: "#f7f6f2", dark: "#232522" };

export function sitePublic(env = process.env) {
  const value = env.SITE_PUBLIC ?? "";
  if (value === "" || value === "0") return false;
  if (value === "1") return true;
  throw new Error(
    `SITE_PUBLIC must be unset, 0, or 1, not ${JSON.stringify(value)}`,
  );
}

export function documentationIdentity(env = process.env) {
  const version = env.WIZZY_DOCS_VERSION ?? "unreleased";
  const languageLevel = env.WIZZY_LANGUAGE_LEVEL ?? "unreleased";
  const sourceCommit = env.WIZZY_SOURCE_COMMIT ?? "working-tree";
  const released =
    versionPattern.test(version) &&
    languagePattern.test(languageLevel) &&
    languageLevel !== "unreleased" &&
    commitPattern.test(sourceCommit);

  if (sitePublic(env) && !released) {
    throw new Error(
      "SITE_PUBLIC=1 requires WIZZY_DOCS_VERSION as semver, a released " +
        "WIZZY_LANGUAGE_LEVEL, and WIZZY_SOURCE_COMMIT as a 40-character SHA",
    );
  }

  return { version, languageLevel, sourceCommit, released };
}

// Major social crawlers do not render SVG previews.
export function socialCard(indexable) {
  return indexable
    ? { file: "social-card.png", type: "image/png" }
    : { file: "social-card.svg", type: "image/svg+xml" };
}
