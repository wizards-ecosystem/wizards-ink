// One source for what the site tells crawlers and social clients.

import {
  versionPattern,
  languagePattern,
  commitPattern,
} from "./snapshot-manifest.mjs";

export const siteName = "Wizzy";

export const siteDescription =
  "An experimental language for backend and userland software whose compiler checks value semantics, structured concurrency, and program authority.";

export function socialImageAlt() {
  return "The Wizard's Ink, home of Wizzy. Experimental.";
}

export const socialImageWidth = 1200;
export const socialImageHeight = 630;

// `--wiz-paper` in src/styles/tokens.css, for the browser chrome.
export const themeColor = { light: "#f7f6f2", dark: "#232522" };

function siteMode(env) {
  const value = env.SITE_PUBLIC ?? "";
  if (value === "" || value === "0") return "private";
  if (value === "1") return "release";
  if (value === "docs") return value;
  throw new Error(
    `SITE_PUBLIC must be unset, 0, 1, or docs, not ${JSON.stringify(value)}`,
  );
}

export function sitePublic(env = process.env) {
  return siteMode(env) !== "private";
}

export function sitePublicDocs(env = process.env) {
  return siteMode(env) === "docs";
}

export function documentationIdentity(env = process.env) {
  const mode = siteMode(env);
  if (mode === "docs") {
    if (
      env.WIZZY_DOCS_VERSION ||
      env.WIZZY_LANGUAGE_LEVEL ||
      env.WIZZY_SOURCE_COMMIT
    ) {
      throw new Error(
        "The public documentation site cannot declare a released version or language level",
      );
    }
    return {
      version: "unreleased",
      languageLevel: "unreleased",
      sourceCommit: "public-docs",
      released: false,
    };
  }
  const version = env.WIZZY_DOCS_VERSION ?? "unreleased";
  const languageLevel = env.WIZZY_LANGUAGE_LEVEL ?? "unreleased";
  const sourceCommit = env.WIZZY_SOURCE_COMMIT ?? "working-tree";
  const released =
    versionPattern.test(version) &&
    languagePattern.test(languageLevel) &&
    languageLevel !== "unreleased" &&
    commitPattern.test(sourceCommit);

  if (mode === "release" && !released) {
    throw new Error(
      "SITE_PUBLIC=1 requires WIZZY_DOCS_VERSION as semver, a released " +
        "WIZZY_LANGUAGE_LEVEL, and WIZZY_SOURCE_COMMIT as a 40-character SHA",
    );
  }

  return { version, languageLevel, sourceCommit, released };
}

export function releaseStatus(env = process.env) {
  const { released, version } = documentationIdentity(env);
  return released
    ? `Wizzy ${version} is an experimental preview release, not for production use.`
    : "Wizzy is experimental, not for production use. GitHub Releases lists every published version; while it lists none, build Wizzy from source.";
}

// Major social crawlers do not render SVG previews.
export function socialCard(indexable) {
  return indexable
    ? { file: "social-card.png", type: "image/png" }
    : { file: "social-card.svg", type: "image/svg+xml" };
}
