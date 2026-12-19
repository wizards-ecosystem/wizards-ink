#!/usr/bin/env node

import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFile, readdir } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";
import {
  firstSegment,
  markdownPath,
  optionalIds,
  writerSections,
} from "../src/lib/agent-docs.ts";
import { sitePublicDocs } from "./site-metadata.mjs";
import { normalizedBase } from "./route-manifest.mjs";
import { exampleSources } from "../src/generated/examples.mjs";
import {
  validateSnapshotIndex,
  validateSnapshotManifest,
} from "./snapshot-manifest.mjs";

const siteRoot = path.resolve(
  path.dirname(fileURLToPath(import.meta.url)),
  "..",
);
const dist = path.join(siteRoot, "dist");
const base = normalizedBase(process.env.BASE_PATH);
const routePrefix = base === "/" ? "/" : `${base}/`;
const documentationRoots = new Set(
  (
    await readdir(path.join(siteRoot, "src", "content", "docs"), {
      withFileTypes: true,
    })
  )
    .filter((entry) => entry.isDirectory())
    .map((entry) => entry.name),
);

async function filesBelow(directory, prefix = "") {
  const files = [];
  for (const entry of await readdir(directory, { withFileTypes: true })) {
    const relative = path.posix.join(prefix, entry.name);
    if (entry.isDirectory())
      files.push(
        ...(await filesBelow(path.join(directory, entry.name), relative)),
      );
    else if (entry.isFile()) files.push(relative);
  }
  return files;
}

function digest(bytes) {
  return createHash("sha256").update(bytes).digest("hex");
}

export async function checkMachineDocs(root = dist) {
  const files = await filesBelow(root);
  const names = new Set(files);
  for (const htmlName of files.filter((name) => name.endsWith("/index.html"))) {
    const first = htmlName.split("/")[0];
    if (!sitePublicDocs() && !documentationRoots.has(first)) continue;
    const markdownName = `${htmlName.slice(0, -"/index.html".length)}.md`;
    assert.ok(names.has(markdownName), `missing Markdown twin for ${htmlName}`);
    const html = await readFile(
      path.join(root, ...htmlName.split("/")),
      "utf8",
    );
    const expectedHref = `${routePrefix}${markdownName}`;
    assert.match(
      html,
      new RegExp(
        `<link rel="alternate" type="text/markdown" href="${expectedHref.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}"`,
      ),
      `missing Markdown alternate for ${htmlName}`,
    );
  }

  for (const name of files.filter((file) => file.endsWith(".md"))) {
    const markdown = await readFile(
      path.join(root, ...name.split("/")),
      "utf8",
    );
    assert.doesNotMatch(markdown, /^import\s+.*\.astro["'];?\s*$/m, name);
    assert.doesNotMatch(markdown, /<WizzyExample\b/, name);
  }

  const llms = await readFile(path.join(root, "llms.txt"), "utf8");
  const linked = new Set();
  for (const [, pathname] of llms.matchAll(
    /\]\(https?:\/\/[^/]+(\/[^)#?]+\.md)(?:[?#][^)]*)?\)/g,
  )) {
    assert.ok(
      pathname.startsWith(routePrefix),
      `llms.txt target escapes the site base: ${pathname}`,
    );
    const relative = pathname.slice(routePrefix.length);
    assert.ok(names.has(relative), `llms.txt target is missing: ${relative}`);
    linked.add(relative);
  }
  const indexed = [
    ...files.filter(
      (name) =>
        name.endsWith(".md") &&
        writerSections.some(
          (section) =>
            firstSegment(name.slice(0, -".md".length)) === section.prefix,
        ),
    ),
    ...optionalIds.map(markdownPath),
  ];
  for (const route of indexed)
    assert.ok(linked.has(route), `llms.txt does not link ${route}`);
  const full = await readFile(path.join(root, "llms-full.txt"), "utf8");
  assert.doesNotMatch(full, /<WizzyExample\b/);
  assert.doesNotMatch(
    full,
    /<!-- wizzy-doc:[^>]*; route=project\/launch(?:\/| )/,
    "llms-full.txt includes internal launch operations",
  );

  if (sitePublicDocs()) {
    const expected = files
      .filter((file) => file.endsWith("/index.html"))
      .map((file) => file.slice(0, -"/index.html".length))
      .filter(
        (id) =>
          writerSections.some(({ prefix }) => firstSegment(id) === prefix) ||
          [
            "downloads",
            "design/tooling",
            "design/authority",
            "design/concurrency",
          ].includes(id),
      )
      .sort();
    const exported = [...full.matchAll(/<!-- wizzy-doc: route=([^ ]+) -->/g)]
      .map(([, id]) => id.replace(/\/index$/, ""))
      .sort();
    assert.deepEqual(
      exported,
      expected,
      "full export differs from public documentation",
    );
    assert.match(full, /"make a project in Wizzy"/);
    assert.match(full, /wzi skill install --claude.*wzi skill install --codex/);
    assert.match(full, /wzi new hello_wizzy[\s\S]+wzi run --allow io/);
    assert.match(full, /skills\/wizzy-language\.zip/);
    assert.ok(
      names.has("skills/wizzy-language.zip"),
      "missing standalone skill ZIP",
    );
    const example = "examples/concurrency.wzi";
    assert.equal(
      await readFile(path.join(root, example), "utf8"),
      exampleSources.concurrency,
      "the public example must reproduce its checked source exactly",
    );
    const start = llms.split("## Coding agents", 1)[0];
    assert.ok(
      start.includes(`${routePrefix}${example}`) &&
        start.includes(`${routePrefix}learn/first-project.md`),
      "the agent index must link the example and first project in its opening section",
    );
    assert.ok(
      files.every((file) => !file.startsWith("versions/")),
      "public docs cannot emit release versions",
    );
  }

  const indexName = "versions/index.json";
  if (!names.has(indexName)) return;
  const index = validateSnapshotIndex(
    JSON.parse(
      await readFile(path.join(root, "versions", "index.json"), "utf8"),
    ),
  );
  for (const record of index.versions) {
    const manifestName = record.manifest.replace(/^\//, "");
    assert.ok(names.has(manifestName), `missing ${record.manifest}`);
    const manifest = validateSnapshotManifest(
      JSON.parse(
        await readFile(path.join(root, ...manifestName.split("/")), "utf8"),
      ),
      record,
    );
    for (const [name, expected] of Object.entries(manifest.files)) {
      const fileName = `versions/${record.version}/${name}`;
      assert.ok(names.has(fileName), `missing ${fileName}`);
      assert.equal(
        digest(await readFile(path.join(root, ...fileName.split("/")))),
        expected,
        fileName,
      );
    }
  }
}

await checkMachineDocs();
