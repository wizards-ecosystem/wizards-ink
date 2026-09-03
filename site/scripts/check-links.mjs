import { access, readFile, readdir, stat } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { parse } from "parse5";
import { normalizedBase } from "./route-manifest.mjs";
import { sitePublic } from "./site-metadata.mjs";

const siteRoot = path.resolve(
  path.dirname(fileURLToPath(import.meta.url)),
  "..",
);
const outputRoot = path.join(siteRoot, "dist");
const externalMode = process.argv.includes("--external");
const base = normalizedBase(process.env.BASE_PATH);
const indexable = sitePublic();
const rasterSocialImage = /\.(?:png|jpe?g)$/i;
const basePrefix = base === "/" ? "" : base;
const origin = new URL(process.env.SITE_URL ?? "https://wizzy.invalid");

async function filesBelow(directory) {
  const files = [];
  for (const entry of await readdir(directory, { withFileTypes: true })) {
    const target = path.join(directory, entry.name);
    if (entry.isDirectory()) files.push(...(await filesBelow(target)));
    else if (entry.isFile()) files.push(target);
  }
  return files;
}

function elementsBelow(node, elements = []) {
  if (node.tagName) elements.push(node);
  for (const child of node.childNodes ?? []) elementsBelow(child, elements);
  if (node.content) elementsBelow(node.content, elements);
  return elements;
}

function attribute(element, name) {
  return element.attrs?.find((candidate) => candidate.name === name)?.value;
}

function textOf(node) {
  if (node.nodeName === "#text") return node.value ?? "";
  return (node.childNodes ?? []).map(textOf).join("");
}

function publicPath(file) {
  const relative = path.relative(outputRoot, file).split(path.sep).join("/");
  if (relative === "index.html") return `${basePrefix}/`;
  if (relative.endsWith("/index.html")) {
    return `${basePrefix}/${relative.slice(0, -10)}`.replace(/\/+/g, "/");
  }
  return `${basePrefix}/${relative}`.replace(/\/+/g, "/");
}

function localPathname(url, context) {
  let decoded;
  try {
    decoded = decodeURIComponent(url.pathname);
  } catch {
    throw new Error(`${context}: invalid URL encoding in ${url.pathname}`);
  }
  if (
    basePrefix &&
    decoded !== basePrefix &&
    !decoded.startsWith(`${basePrefix}/`)
  ) {
    throw new Error(
      `${context}: root-absolute URL escapes BASE_PATH ${basePrefix}: ${decoded}`,
    );
  }
  const withoutBase = basePrefix
    ? decoded.slice(basePrefix.length) || "/"
    : decoded;
  const relative = withoutBase.replace(/^\/+/, "");
  const target = path.resolve(outputRoot, ...relative.split("/"));
  const containment = path.relative(outputRoot, target);
  if (containment.startsWith("..") || path.isAbsolute(containment)) {
    throw new Error(`${context}: resolved path escapes dist/: ${decoded}`);
  }
  return { relative, target };
}

async function existingTarget(url, context) {
  const { relative, target } = localPathname(url, context);
  const candidates = [target];
  if (url.pathname.endsWith("/") || !path.extname(relative))
    candidates.push(path.join(target, "index.html"));
  if (!path.extname(relative)) candidates.push(`${target}.html`);
  for (const candidate of candidates) {
    try {
      if ((await stat(candidate)).isFile()) return candidate;
    } catch {
      // Try the next static-output shape.
    }
  }
  throw new Error(`${context}: missing internal target ${url.pathname}`);
}

function referenceValues(elements) {
  const values = [];
  for (const element of elements) {
    for (const name of ["href", "src", "poster"]) {
      const value = attribute(element, name);
      if (value) values.push({ element, name, value });
    }
    const srcset = attribute(element, "srcset");
    if (srcset) {
      for (const candidate of srcset.split(",")) {
        const value = candidate.trim().split(/\s+/, 1)[0];
        if (value) values.push({ element, name: "srcset", value });
      }
    }
  }
  return values;
}

function htmlFacts(file, source) {
  const document = parse(source);
  const elements = elementsBelow(document);
  const ids = new Set();
  for (const element of elements) {
    const id = attribute(element, "id");
    if (!id) continue;
    if (ids.has(id))
      throw new Error(`${path.relative(outputRoot, file)}: duplicate id ${id}`);
    ids.add(id);
  }
  return { document, elements, ids, references: referenceValues(elements) };
}

function metadataValue(elements, property, value) {
  return (
    elements.find(
      (element) =>
        element.tagName === "meta" && attribute(element, property) === value,
    ) &&
    attribute(
      elements.find(
        (element) =>
          element.tagName === "meta" && attribute(element, property) === value,
      ),
      "content",
    )
  );
}

function checkPageStructure(file, facts) {
  const label = path.relative(outputRoot, file);
  const html = facts.elements.find((element) => element.tagName === "html");
  if (attribute(html, "lang") !== "en")
    throw new Error(`${label}: expected html[lang=en]`);
  const h1 = facts.elements.filter((element) => element.tagName === "h1");
  if (h1.length !== 1)
    throw new Error(`${label}: expected one h1, found ${h1.length}`);
  const main = facts.elements.filter((element) => element.tagName === "main");
  if (main.length !== 1)
    throw new Error(
      `${label}: expected one main landmark, found ${main.length}`,
    );
  const title = facts.elements.find((element) => element.tagName === "title");
  if (!title || !textOf(title).trim())
    throw new Error(`${label}: missing title`);
  if (!metadataValue(facts.elements, "name", "description")) {
    throw new Error(`${label}: missing meta description`);
  }
  const canonical = facts.elements.find(
    (element) =>
      element.tagName === "link" && attribute(element, "rel") === "canonical",
  );
  const canonicalHref = canonical && attribute(canonical, "href");
  if (
    !canonicalHref ||
    !/^https?:\/\//.test(canonicalHref) ||
    /localhost|\.invalid/.test(canonicalHref)
  ) {
    throw new Error(`${label}: missing production canonical URL`);
  }
  const socialImage = metadataValue(facts.elements, "property", "og:image");
  if (
    !socialImage ||
    !/^https?:\/\//.test(socialImage) ||
    /localhost|\.invalid/.test(socialImage)
  ) {
    throw new Error(`${label}: missing absolute production og:image`);
  }
  if (indexable && !rasterSocialImage.test(new URL(socialImage).pathname)) {
    throw new Error(
      `${label}: a published build needs a raster og:image, not ${socialImage}`,
    );
  }
  const robots = metadataValue(facts.elements, "name", "robots");
  if (indexable && robots) {
    throw new Error(`${label}: published build still carries robots=${robots}`);
  }
  if (!indexable && robots !== "noindex, nofollow") {
    throw new Error(
      `${label}: an unpublished build must carry robots=noindex, nofollow`,
    );
  }
  for (const image of facts.elements.filter(
    (element) => element.tagName === "img",
  )) {
    if (attribute(image, "alt") === undefined)
      throw new Error(`${label}: image is missing alt`);
  }
  for (const link of facts.elements.filter(
    (element) => element.tagName === "a",
  )) {
    const name =
      `${textOf(link)} ${attribute(link, "aria-label") ?? ""}`.trim();
    if (!name) throw new Error(`${label}: link has no accessible name`);
  }
}

async function buildInventory() {
  const htmlFiles = (await filesBelow(outputRoot)).filter((file) =>
    file.endsWith(".html"),
  );
  const pages = new Map();
  for (const file of htmlFiles) {
    const source = await readFile(file, "utf8");
    pages.set(path.resolve(file), { file, source, ...htmlFacts(file, source) });
  }
  return pages;
}

async function checkInternal(pages) {
  const failures = [];
  for (const page of pages.values()) {
    try {
      checkPageStructure(page.file, page);
    } catch (error) {
      failures.push(error.message);
    }
    const pageUrl = new URL(publicPath(page.file), origin);
    for (const reference of page.references) {
      if (/^(?:data:|mailto:|tel:|javascript:)/i.test(reference.value))
        continue;
      let url;
      try {
        url = new URL(reference.value, pageUrl);
      } catch {
        failures.push(
          `${path.relative(outputRoot, page.file)}: invalid ${reference.name}=${reference.value}`,
        );
        continue;
      }
      if (url.origin !== origin.origin) continue;
      try {
        const target = await existingTarget(
          url,
          path.relative(outputRoot, page.file),
        );
        if (url.hash && target.endsWith(".html")) {
          const targetPage = pages.get(path.resolve(target));
          const anchor = decodeURIComponent(url.hash.slice(1));
          if (anchor && !targetPage?.ids.has(anchor)) {
            throw new Error(
              `${path.relative(outputRoot, page.file)}: missing anchor ${url.hash} in ${url.pathname}`,
            );
          }
        }
      } catch (error) {
        failures.push(error.message);
      }
    }
  }

  for (const route of [
    "index.html",
    "learn/index.html",
    "reference/index.html",
    "concepts/index.html",
    "design/index.html",
    "project/status/index.html",
    "project/roadmap/index.html",
    "project/contributing/index.html",
    "community/index.html",
    "404.html",
    "robots.txt",
    "llms.txt",
    "sitemap-index.xml",
  ]) {
    try {
      await access(path.join(outputRoot, ...route.split("/")));
    } catch {
      failures.push(`missing required build output: ${route}`);
    }
  }
  const outputFiles = (await filesBelow(outputRoot)).map((file) =>
    path.relative(outputRoot, file).split(path.sep).join("/"),
  );
  const pagefindBundle = outputFiles.find((file) =>
    /^(?:_?pagefind)\/pagefind\.js$/.test(file),
  );
  if (!pagefindBundle) {
    failures.push("missing Pagefind browser bundle");
  } else {
    const pagefindRoot = pagefindBundle.slice(0, -"/pagefind.js".length);
    const artifactFamilies = [
      [
        "entry manifest",
        (file) => file === `${pagefindRoot}/pagefind-entry.json`,
      ],
      [
        "metadata",
        (file) =>
          file.startsWith(`${pagefindRoot}/pagefind.`) &&
          file.endsWith(".pf_meta"),
      ],
      [
        "index",
        (file) =>
          file.startsWith(`${pagefindRoot}/index/`) &&
          file.endsWith(".pf_index"),
      ],
      [
        "fragment",
        (file) =>
          file.startsWith(`${pagefindRoot}/fragment/`) &&
          file.endsWith(".pf_fragment"),
      ],
      [
        "WebAssembly runtime",
        (file) =>
          file.startsWith(`${pagefindRoot}/wasm.`) &&
          file.endsWith(".pagefind"),
      ],
    ];
    for (const [label, matches] of artifactFamilies) {
      if (!outputFiles.some(matches)) {
        failures.push(`missing Pagefind ${label} artifact`);
      }
    }
  }
  const homepage = await readFile(path.join(outputRoot, "index.html"), "utf8");
  if (
    !homepage.includes('data-language="wzi"') ||
    !homepage.includes("<span style=")
  ) {
    failures.push(
      "homepage does not contain emitted wzi syntax-highlighting spans",
    );
  }
  if (!homepage.includes("--allow io") || homepage.includes("—allow io")) {
    failures.push(
      "representative CLI source bytes were changed during Markdown rendering",
    );
  }
  const homepageFacts = pages.get(path.join(outputRoot, "index.html"));
  const homepageMain = homepageFacts.elements.find(
    (element) => element.tagName === "main",
  );
  const mainText = textOf(homepageMain).replace(/\s+/g, " ");
  if (
    mainText.length < 1_500 ||
    !mainText.includes("Readable systems software")
  ) {
    failures.push("homepage is not meaningfully readable from static HTML");
  }
  for (const phrase of [
    "Failures use Result and prefix try",
    "green tasks use spawn inside scope",
    "without async/await coloring",
    "uses clauses, wzi capabilities",
    "and wzi run --allow",
    "before main starts",
    "missing fs.read authority",
    "Inspect the examples and the cross-platform workflow",
    "retained in the differential harness, formatter tests, and the scheduled soak gate",
    "general speed claim. Read every row",
    "unsupported forms. See the boundary",
  ]) {
    if (!mainText.includes(phrase)) {
      failures.push(`homepage rendered text lost spacing in: ${phrase}`);
    }
  }
  const documentText = textOf(homepageFacts.document).replace(/\s+/g, " ");
  if (!documentText.includes("Dual-licensed under MIT or Apache-2.0.")) {
    failures.push("homepage footer rendered text lost license spacing");
  }
  const tour = await readFile(
    path.join(outputRoot, "learn", "tour", "index.html"),
    "utf8",
  );
  if (!tour.includes("/edit/main/site/src/content/docs/learn/tour.mdx")) {
    failures.push(
      "site-authored edit link does not point at its canonical source",
    );
  }
  const roadmap = await readFile(
    path.join(outputRoot, "project", "roadmap", "index.html"),
    "utf8",
  );
  if (!roadmap.includes("/edit/main/ROADMAP.md")) {
    failures.push("staged edit link does not point at ROADMAP.md");
  }
  // A base path that survived shell mangling stays self-consistent across canonical
  // URLs and internal links, so the published origin is checked here directly.
  const publicPrefix = `${origin.origin}${basePrefix}/`;
  for (const file of outputFiles.filter((candidate) =>
    /^sitemap.*\.xml$/.test(candidate),
  )) {
    const source = await readFile(
      path.join(outputRoot, ...file.split("/")),
      "utf8",
    );
    for (const [, location] of source.matchAll(/<loc>([^<]+)<\/loc>/g)) {
      if (!location.startsWith(publicPrefix))
        failures.push(`${file}: ${location} is not under ${publicPrefix}`);
    }
  }
  const robotsTxt = await readFile(path.join(outputRoot, "robots.txt"), "utf8");
  if (/localhost|\.invalid/.test(robotsTxt))
    failures.push("robots.txt contains a placeholder origin");
  if (indexable) {
    if (!robotsTxt.includes(`Sitemap: ${publicPrefix}sitemap-index.xml`))
      failures.push("robots.txt does not advertise the published sitemap");
  } else if (!/^Disallow: \/$/m.test(robotsTxt)) {
    failures.push("an unpublished build must disallow crawlers in robots.txt");
  }
  if (failures.length) {
    throw new Error(
      `internal site validation failed:\n${failures.map((failure) => `- ${failure}`).join("\n")}`,
    );
  }
  process.stdout.write(
    `checked ${pages.size} HTML pages and ${outputFiles.length} static files\n`,
  );
}

async function checkExternal(pages) {
  const urls = new Set();
  for (const page of pages.values()) {
    const pageUrl = new URL(publicPath(page.file), origin);
    for (const reference of page.references) {
      let url;
      try {
        url = new URL(reference.value, pageUrl);
      } catch {
        continue;
      }
      if (
        !["http:", "https:"].includes(url.protocol) ||
        url.origin === origin.origin
      )
        continue;
      url.hash = "";
      urls.add(url.href);
    }
  }
  const queue = [...urls].sort();
  let failed = 0;
  async function worker() {
    while (queue.length) {
      const url = queue.shift();
      const controller = new AbortController();
      const timer = setTimeout(() => controller.abort(), 8_000);
      try {
        const response = await fetch(url, {
          method: "HEAD",
          redirect: "follow",
          signal: controller.signal,
          headers: { "user-agent": "wizards-ink-site-link-check/1.0" },
        });
        if (
          !response.ok &&
          response.status !== 403 &&
          response.status !== 405 &&
          response.status !== 429
        ) {
          failed += 1;
          process.stderr.write(
            `external link warning: ${response.status} ${url}\n`,
          );
        }
      } catch (error) {
        failed += 1;
        process.stderr.write(
          `external link warning: ${url}: ${error.message}\n`,
        );
      } finally {
        clearTimeout(timer);
      }
    }
  }
  await Promise.all(
    Array.from({ length: Math.min(16, queue.length) }, () => worker()),
  );
  process.stdout.write(
    `probed ${urls.size} external URLs (${failed} warnings, non-blocking)\n`,
  );
}

await access(outputRoot).catch(() => {
  throw new Error("site/dist does not exist; run the production build first");
});
const pages = await buildInventory();
if (externalMode) await checkExternal(pages);
else await checkInternal(pages);
