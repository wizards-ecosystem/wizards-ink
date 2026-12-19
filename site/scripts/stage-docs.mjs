import {
  access,
  copyFile,
  mkdir,
  readFile,
  readdir,
  realpath,
  rm,
  stat,
  writeFile,
} from "node:fs/promises";
import path from "node:path";
import { pathToFileURL } from "node:url";
import { unified } from "unified";
import remarkParse from "remark-parse";
import remarkGfm from "remark-gfm";
import remarkStringify from "remark-stringify";
import { visit } from "unist-util-visit";
import GithubSlugger from "github-slugger";
import {
  authorityArtifacts,
  diagnosticExamples,
  runnableExamples,
} from "../examples-manifest.mjs";
import {
  expandIncludes,
  reference,
} from "../../scripts/generate_agent_reference.mjs";
import {
  warnUnmappedMarkdown,
  buildRouteManifest,
  githubBlobBase,
  githubEditBase,
  githubTreeBase,
  repoRoot,
  routeHref,
  siteRoot,
  toPosix,
} from "./route-manifest.mjs";

import { sitePrelaunch } from "./site-metadata.mjs";

const generatedDocs = path.join(
  siteRoot,
  "src",
  "content",
  "docs",
  "canonical",
);
const generatedAssets = path.join(siteRoot, "public", "canonical-assets");
const generatedData = path.join(siteRoot, "src", "generated");

function assertGeneratedTarget(target) {
  const relative = path.relative(siteRoot, path.resolve(target));
  if (relative.startsWith("..") || path.isAbsolute(relative)) {
    throw new Error(`refusing to replace a path outside site/: ${target}`);
  }
}

function isWithin(parent, target) {
  const relative = path.relative(parent, target);
  return (
    relative === "" ||
    (!relative.startsWith("..") && !path.isAbsolute(relative))
  );
}

async function containedExistingPath(parent, target, label) {
  const [realParent, realTarget] = await Promise.all([
    realpath(parent),
    realpath(target),
  ]);
  if (!isWithin(realParent, realTarget)) {
    throw new Error(`${label} escapes ${parent}: ${target}`);
  }
  return realTarget;
}

async function replaceDirectory(target) {
  assertGeneratedTarget(target);
  await rm(target, { recursive: true, force: true });
  await mkdir(target, { recursive: true });
}

function textOf(node) {
  if (typeof node.value === "string") return node.value;
  if (!Array.isArray(node.children)) return "";
  return node.children.map(textOf).join("");
}

function splitSuffix(url) {
  const at = url.search(/[?#]/);
  return at === -1 ? [url, ""] : [url.slice(0, at), url.slice(at)];
}

function relativeRouteHref(fromRoute, toRoute) {
  const from = fromRoute.endsWith("/index")
    ? path.posix.dirname(fromRoute)
    : fromRoute;
  const target = routeHref(toRoute).slice(1);
  let relative = path.posix.relative(from, target);
  if (!relative) relative = ".";
  if (!relative.startsWith(".")) relative = `./${relative}`;
  return relative.endsWith("/") ? relative : `${relative}/`;
}

export function machinePath(route) {
  return route.endsWith("/index") ? `${route.slice(0, -6)}.md` : `${route}.md`;
}

function relativeMachineHref(fromRoute, toRoute) {
  const from = path.posix.dirname(machinePath(fromRoute));
  let relative = path.posix.relative(from, machinePath(toRoute));
  if (!relative.startsWith(".")) relative = `./${relative}`;
  return relative;
}

function relativeAssetHref(fromRoute, assetRoute) {
  const from = fromRoute.endsWith("/index")
    ? path.posix.dirname(fromRoute)
    : fromRoute;
  let relative = path.posix.relative(from, assetRoute);
  if (!relative.startsWith(".")) relative = `./${relative}`;
  return relative;
}

async function exists(target) {
  try {
    await access(target);
    return true;
  } catch {
    return false;
  }
}

async function resolveLocalSource(fromSource, urlPath) {
  let decoded;
  try {
    decoded = decodeURIComponent(urlPath);
  } catch {
    throw new Error(
      `${fromSource}: local link is not valid URL encoding: ${urlPath}`,
    );
  }
  if (decoded.includes("\\") || decoded.includes("\0")) {
    throw new Error(
      `${fromSource}: local link contains a forbidden path character: ${urlPath}`,
    );
  }
  let source = toPosix(
    path.posix.normalize(
      path.posix.join(path.posix.dirname(fromSource), decoded),
    ),
  );
  if (source === ".." || source.startsWith("../")) return undefined;
  const absolute = path.resolve(repoRoot, ...source.split("/"));
  if (!isWithin(repoRoot, absolute)) return undefined;
  if (!(await exists(absolute))) return undefined;
  await containedExistingPath(repoRoot, absolute, `${fromSource}: local link`);
  if ((await stat(absolute)).isDirectory()) {
    const readme = path.posix.join(source, "README.md");
    const readmePath = path.resolve(repoRoot, ...readme.split("/"));
    if (await exists(readmePath)) {
      await containedExistingPath(
        repoRoot,
        readmePath,
        `${fromSource}: local link`,
      );
      return { source: readme, directory: false };
    }
    return { source: source.replace(/\/$/, ""), directory: true };
  }
  return { source, directory: false };
}

async function copyCanonicalAsset(source) {
  const from = path.resolve(repoRoot, ...source.split("/"));
  const destination = path.resolve(generatedAssets, ...source.split("/"));
  await containedExistingPath(repoRoot, from, "canonical asset");
  if (!isWithin(generatedAssets, destination)) {
    throw new Error(
      `canonical asset destination escapes generated assets: ${source}`,
    );
  }
  await mkdir(path.dirname(destination), { recursive: true });
  await copyFile(from, destination);
}

export async function transformMarkdown(
  source,
  sourceText,
  routes,
  options = {},
) {
  const routeBySource = new Map(routes.map((entry) => [entry.source, entry]));
  const entry = routeBySource.get(source);
  if (!entry) throw new Error(`no route for ${source}`);
  const processor = unified()
    .use(remarkParse)
    .use(remarkGfm)
    .use(remarkStringify, {
      bullet: "-",
      fences: true,
      listItemIndent: "one",
    });
  const tree = processor.parse(sourceText);
  const slugger = new GithubSlugger();
  const children = [];
  const unmatchedAliases = new Map(
    (entry.anchorAliases ?? []).map((alias) => [alias.alias, alias.target]),
  );
  if (unmatchedAliases.size !== (entry.anchorAliases ?? []).length) {
    throw new Error(`${source}: duplicate reviewed anchor alias`);
  }
  for (const node of tree.children) {
    if (node.type === "heading") {
      const heading = slugger.slug(textOf(node));
      for (const alias of entry.anchorAliases ?? []) {
        if (alias.target === heading) {
          children.push({
            type: "html",
            value: `<span id="${alias.alias}" aria-hidden="true"></span>`,
          });
          unmatchedAliases.delete(alias.alias);
        }
      }
    }
    children.push(node);
  }
  if (unmatchedAliases.size) {
    throw new Error(
      `${source}: reviewed anchor alias target is missing: ${[...unmatchedAliases.values()].join(", ")}`,
    );
  }
  tree.children = children;
  const firstHeading = tree.children.find(
    (node) => node.type === "heading" && node.depth === 1,
  );
  const title =
    entry.title ?? (firstHeading ? textOf(firstHeading).trim() : undefined);
  if (!title)
    throw new Error(`${source} needs an H1 or an explicit title override`);
  if (firstHeading && !options.machine) {
    const originalTitleAnchor = new GithubSlugger().slug(textOf(firstHeading));
    tree.children.splice(tree.children.indexOf(firstHeading), 1, {
      type: "html",
      value: `<span id="${originalTitleAnchor}" aria-hidden="true"></span>`,
    });
    for (const node of tree.children) {
      if (node.type === "heading" && node.depth === 1) node.depth = 2;
    }
  }

  const firstParagraph = tree.children.find(
    (node) => node.type === "paragraph",
  );
  const paragraph = firstParagraph
    ? textOf(firstParagraph).replace(/\s+/g, " ").trim()
    : "";
  const description =
    paragraph.length > 180
      ? `${paragraph.slice(0, 177).trimEnd()}...`
      : paragraph;
  const pending = [];
  const imageDefinitions = new Set();
  visit(tree, "imageReference", (node) =>
    imageDefinitions.add(node.identifier),
  );
  visit(tree, (node) => {
    if (
      node.type !== "link" &&
      node.type !== "image" &&
      node.type !== "definition"
    )
      return;
    const url = node.url;
    if (
      !url ||
      url.startsWith("#") ||
      /^[a-z][a-z+.-]*:/i.test(url) ||
      url.startsWith("/")
    )
      return;
    pending.push(
      (async () => {
        const [urlPath, suffix] = splitSuffix(url);
        const target = await resolveLocalSource(source, urlPath);
        if (!target) {
          console.warn(`${source}: local link does not exist: ${url}`);
          return;
        }
        const targetRoute = routeBySource.get(target.source);
        if (targetRoute) {
          const href = options.machine
            ? relativeMachineHref(entry.route, targetRoute.route)
            : relativeRouteHref(entry.route, targetRoute.route);
          node.url = `${href}${suffix}`;
          return;
        }
        if (
          node.type === "image" ||
          (node.type === "definition" && imageDefinitions.has(node.identifier))
        ) {
          if (target.directory)
            throw new Error(`${source}: image target is a directory: ${url}`);
          await (options.copyAsset ?? copyCanonicalAsset)(target.source);
          const assetRoute = `canonical-assets/${target.source}`;
          node.url = options.machine
            ? `/${assetRoute}${suffix}`
            : `${relativeAssetHref(entry.route, assetRoute)}${suffix}`;
          return;
        }
        node.url = `${target.directory ? githubTreeBase : githubBlobBase}${target.source}${suffix}`;
      })(),
    );
  });
  await Promise.all(pending);

  if (options.machine) return `${processor.stringify(tree).trim()}\n`;

  const frontmatter = [
    "---",
    `title: ${JSON.stringify(title)}`,
    `slug: ${JSON.stringify(routeHref(entry.route).replace(/^\/|\/$/g, ""))}`,
    ...(description ? [`description: ${JSON.stringify(description)}`] : []),
    `editUrl: ${JSON.stringify(`${githubEditBase}${source}`)}`,
    `canonicalSource: ${JSON.stringify(source)}`,
    ...(entry.searchable ? [] : ["pagefind: false"]),
    "---",
    "",
  ].join("\n");
  return `${frontmatter}${processor.stringify(tree).trimStart()}`;
}

async function copyTree(source, destination) {
  await mkdir(destination, { recursive: true });
  const entries = await readdir(source, { withFileTypes: true });
  for (const entry of entries.sort((left, right) =>
    left.name.localeCompare(right.name),
  )) {
    const from = path.join(source, entry.name);
    const to = path.join(destination, entry.name);
    if (entry.isDirectory()) await copyTree(from, to);
    else if (entry.isFile()) await copyFile(from, to);
  }
}

async function generatedExamplesModule(prelaunch) {
  const exampleSources = {};
  const displayed = prelaunch ? [{ name: "concurrency" }] : runnableExamples;
  for (const example of displayed) {
    exampleSources[example.name] = await readFile(
      path.join(repoRoot, "examples", "site", `${example.name}.wzi`),
      "utf8",
    );
  }
  for (const example of prelaunch ? [] : diagnosticExamples) {
    exampleSources[example.name] = await readFile(
      path.join(repoRoot, "examples", "site", ...example.path.split("/")),
      "utf8",
    );
  }
  const artifactPaths = {
    denied: authorityArtifacts.denied,
    typedHole: diagnosticExamples.find(
      (example) => example.name === "typed_hole",
    )?.artifact,
  };
  const artifacts = {};
  for (const [name, relative] of prelaunch
    ? []
    : Object.entries(artifactPaths)) {
    if (!relative) throw new Error(`missing example artifact path: ${name}`);
    artifacts[name] = await readFile(
      path.join(repoRoot, "examples", "site", ...relative.split("/")),
      "utf8",
    );
  }
  return [
    `export const exampleSources = Object.freeze(${JSON.stringify(exampleSources, null, 2)});`,
    `export const exampleArtifacts = Object.freeze(${JSON.stringify(artifacts, null, 2)});`,
    "",
  ].join("\n");
}

async function workspaceVersion() {
  const manifest = await readFile(path.join(repoRoot, "Cargo.toml"), "utf8");
  const version = manifest.match(
    /^\[workspace\.package\][^[]*?^version = "([^"]+)"/m,
  )?.[1];
  if (!version)
    throw new Error("Cargo.toml has no [workspace.package] version");
  return version;
}

export async function stageDocs() {
  const prelaunch = sitePrelaunch();
  const routes = prelaunch ? [] : await buildRouteManifest();
  if (!prelaunch) await warnUnmappedMarkdown(routes);
  await Promise.all([
    replaceDirectory(generatedDocs),
    replaceDirectory(generatedAssets),
    replaceDirectory(generatedData),
  ]);

  for (const entry of routes) {
    const sourcePath = path.join(repoRoot, ...entry.source.split("/"));
    const outputPath = path.join(
      generatedDocs,
      ...`${entry.route}.md`.split("/"),
    );
    const text = await readFile(sourcePath, "utf8");
    const transformed = await transformMarkdown(
      entry.source,
      entry.source === reference ? await expandIncludes(text, reference) : text,
      routes,
    );
    await mkdir(path.dirname(outputPath), { recursive: true });
    await writeFile(outputPath, transformed.replace(/\r\n/g, "\n"), "utf8");
  }

  if (prelaunch) {
    const expected = path.join(generatedData, "examples", "expected");
    await mkdir(expected, { recursive: true });
    await Promise.all([
      copyFile(
        path.join(
          repoRoot,
          "examples",
          "site",
          "expected",
          "concurrency.stdout",
        ),
        path.join(expected, "concurrency.stdout"),
      ),
      copyFile(
        path.join(repoRoot, "LICENSE-MIT"),
        path.join(generatedAssets, "example-license.txt"),
      ),
    ]);
  } else {
    await copyTree(
      path.join(repoRoot, "examples", "site"),
      path.join(generatedData, "examples"),
    );
  }
  await writeFile(
    path.join(generatedData, "routes.json"),
    `${JSON.stringify(routes, null, 2)}\n`,
    "utf8",
  );
  await writeFile(
    path.join(generatedData, "examples.mjs"),
    await generatedExamplesModule(prelaunch),
    "utf8",
  );
  await writeFile(
    path.join(generatedData, "toolchain.mjs"),
    `export const workspaceVersion = ${JSON.stringify(await workspaceVersion())};\n`,
    "utf8",
  );
  return routes;
}

const isMain =
  process.argv[1] &&
  import.meta.url === pathToFileURL(path.resolve(process.argv[1])).href;
if (isMain) {
  const routes = await stageDocs();
  process.stdout.write(`staged ${routes.length} canonical documents\n`);
}
