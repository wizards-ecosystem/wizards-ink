import assert from "node:assert/strict";
import { readFile, readdir } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { parse } from "parse5";
import { normalizedBase } from "./route-manifest.mjs";
import {
  sitePrelaunch,
  sitePreviewDocs,
  sitePublic,
  sitePublicDocs,
  socialCard,
} from "./site-metadata.mjs";

import { assertPublicWebArtifact } from "./public-web-artifact.mjs";

const output = fileURLToPath(new URL("../dist/", import.meta.url));
const base = normalizedBase(process.env.BASE_PATH);
const root = new URL(base === "/" ? "/" : `${base}/`, process.env.SITE_URL);
const indexable = sitePublic();
const index = "sitemap-index.xml";
const card = socialCard(indexable);
const entries = await readdir(output, { recursive: true, withFileTypes: true });
const files = entries
  .filter((entry) => entry.isFile())
  .map((entry) =>
    path
      .relative(output, path.join(entry.parentPath, entry.name))
      .split(path.sep)
      .join("/"),
  );
const htmlFiles = files.filter((name) => name.endsWith(".html"));
const sitemaps = files.filter((name) => /^sitemap.*\.xml$/.test(name));
const robots = await readFile(path.join(output, "robots.txt"), "utf8");
const canonical = new Set();

function headTags(html) {
  const document = parse(html);
  const head = document.childNodes
    .find((node) => node.nodeName === "html")
    .childNodes.find((node) => node.nodeName === "head");
  return head.childNodes
    .filter((tag) => tag.nodeName === "link" || tag.nodeName === "meta")
    .map((tag) =>
      Object.fromEntries(tag.attrs.map(({ name, value }) => [name, value])),
    );
}

async function locations(file) {
  const xml = await readFile(path.join(output, file), "utf8");
  return Array.from(xml.matchAll(/<loc>([^<]+)<\/loc>/g), ([, url]) => url);
}

if (indexable) {
  assert.ok(
    robots.split("\n").includes(`Sitemap: ${new URL(index, root)}`),
    "public robots.txt must advertise the canonical sitemap",
  );
  assert.ok(sitemaps.includes(index), "missing public sitemap index");
} else {
  assert.equal(robots, "User-agent: *\nDisallow: /\n");
  assert.deepEqual(sitemaps, [], "private preview must not emit sitemap files");
}

assert.ok(files.includes(card.file), `missing social card: ${card.file}`);
for (const file of htmlFiles) {
  const tags = headTags(await readFile(path.join(output, file), "utf8"));
  const noindex = tags.some(
    (tag) => tag.name === "robots" && tag.content?.includes("noindex"),
  );
  assert.equal(noindex, !indexable, `unexpected indexing policy: ${file}`);
  if (!indexable) {
    assert.ok(
      !tags.some((tag) => tag.rel === "sitemap"),
      `preview advertises a sitemap: ${file}`,
    );
  }
  if (file === "404.html") continue;
  const url = new URL(file.replace(/index\.html$/, ""), root).href;
  assert.deepEqual(
    tags.filter((tag) => tag.rel === "canonical").map((tag) => tag.href),
    [url],
    `canonical mismatch: ${file}`,
  );
  assert.deepEqual(
    tags.filter((tag) => tag.property === "og:url").map((tag) => tag.content),
    [url],
    `share URL mismatch: ${file}`,
  );
  assert.deepEqual(
    tags.filter((tag) => tag.property === "og:image").map((tag) => tag.content),
    [new URL(card.file, root).href],
    `social card mismatch: ${file}`,
  );
  canonical.add(url);
}

if (indexable) {
  const chunks = sitemaps.filter((name) => name !== index);
  assert.ok(chunks.length > 0, "missing public sitemap pages");
  assert.deepEqual(
    (await locations(index)).sort(),
    chunks.map((name) => new URL(name, root).href).sort(),
    "sitemap index links outside the configured site",
  );
  for (const file of chunks) {
    for (const url of await locations(file)) {
      assert.ok(
        canonical.delete(url),
        `sitemap URL is noncanonical or duplicated: ${url}`,
      );
    }
  }
  assert.deepEqual(
    [...canonical],
    [],
    "canonical pages are missing from the sitemap",
  );
}
if (sitePrelaunch()) {
  assert.deepEqual(
    htmlFiles.sort(),
    [
      "index.html",
      "404.html",
      ...sitePreviewDocs.map(({ id }) => `${id}/index.html`),
    ].sort(),
    "website preview emitted an unreviewed page",
  );
  const markdown = sitePreviewDocs.map(({ id }) => `${id}.md`);
  assert.deepEqual(
    files.filter((name) => name.endsWith(".md")).sort(),
    [...markdown, "client-licenses.md"].sort(),
    "website preview emitted unreviewed Markdown",
  );
  const staticFiles = new Set([
    ...htmlFiles,
    ...markdown,
    "_headers",
    "brand/ink-header-dark.svg",
    "brand/ink-header.svg",
    "brand/instrument-sans.woff2",
    "brand/newsreader-italic.woff2",
    "brand/newsreader-normal.woff2",
    "canonical-assets/example-license.txt",
    "client-licenses.md",
    "favicon.svg",
    "llms.txt",
    "llms-small.txt",
    "llms-full.txt",
    "pagefind-licenses.txt",
    "robots.txt",
    "social-card.png",
    "social-card.svg",
    ...sitemaps,
  ]);
  const generatedFiles = [
    /^_astro\/[\w.-]+\.(?:css|js)$/,
    /^pagefind\/(?:[\w.-]+\.(?:css|js|json|pagefind|pf_meta)|(?:index|fragment)\/[\w.-]+\.pf_(?:index|fragment))$/,
  ];
  for (const file of files) {
    assert.ok(
      staticFiles.has(file) ||
        generatedFiles.some((pattern) => pattern.test(file)),
      `unreviewed website preview artifact: ${file}`,
    );
    if (!/\.(?:html|md|txt|json|xml|js)$/i.test(file)) continue;
    const outputText = await readFile(path.join(output, file), "utf8");
    assert.ok(
      !/wizards-ecosystem(?:\/|%2f)wizards-ink/i.test(outputText),
      `private source reference: ${file}`,
    );
  }
}
if (sitePublicDocs()) {
  assert.ok(entries.every((entry) => entry.isDirectory() || entry.isFile()), "public artifacts must not contain symlinks");
  for (const name of files) {
    const content = /\.(?:html|md|txt|json|xml|js|css|svg)$/i.test(name)
      ? await readFile(path.join(output, name), "utf8")
      : "";
    assertPublicWebArtifact(name, content);
  }
  for (const name of ["index.html", "downloads/index.html", "learn/installation/index.html", "llms.txt"]) {
    const content = await readFile(path.join(output, name), "utf8");
    assert.ok(!/website preview|source preview|coming soon|not ready yet/i.test(content), `preview branding: ${name}`);
  }
}
console.log(
  `Checked ${indexable ? "public" : "preview"} indexing, canonical URLs, and social cards.`,
);
