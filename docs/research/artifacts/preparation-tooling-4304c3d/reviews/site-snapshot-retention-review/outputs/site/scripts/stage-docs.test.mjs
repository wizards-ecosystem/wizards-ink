import assert from "node:assert/strict";
import { mkdtemp, readFile, rm } from "node:fs/promises";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import {
  auditedMarkdownFiles,
  assertManifestCoverage,
  buildRouteManifest,
  exclusionReason,
  repoRoot,
  routeHref,
  validateRouteManifest,
} from "./route-manifest.mjs";
import { transformMarkdown } from "./stage-docs.mjs";

test("the route manifest covers every audited Markdown source", async () => {
  const routes = await buildRouteManifest();
  await assertManifestCoverage(routes);
  const audited = await auditedMarkdownFiles();
  assert.ok(audited.includes("site/README.md"));
  assert.match(exclusionReason("site/README.md"), /loaded directly/);
  assert.match(exclusionReason("inbox_notes/batch5-website.md"), /prompt/);
  assert.match(
    exclusionReason(
      "docs/research/artifacts/compiler-local-gates-4c6a214/summary.md",
    ),
    /raw hashed evidence/,
  );
  assert.ok(
    !routes.some((entry) =>
      entry.source.startsWith("docs/research/artifacts/"),
    ),
  );
  assert.ok(
    routes.some(
      (entry) =>
        entry.source === "ROADMAP.md" &&
        routeHref(entry.route) === "/project/roadmap/",
    ),
  );
  assert.ok(
    routes.some(
      (entry) =>
        entry.source === "docs/spec/README.md" &&
        routeHref(entry.route) === "/reference/spec/",
    ),
  );
});

test("duplicate sources and routes fail closed", () => {
  assert.throws(
    () =>
      validateRouteManifest([
        { source: "one.md", route: "one" },
        { source: "two.md", route: "one" },
      ]),
    /duplicate public route/,
  );
  assert.throws(
    () =>
      validateRouteManifest([
        { source: "one.md", route: "one" },
        { source: "two.md", route: "one/index" },
      ]),
    /duplicate public route/,
  );
});

test("Markdown links are parsed, rewritten, and keep anchors", async () => {
  const routes = [
    {
      source: "docs/spec/01-lexical.md",
      route: "reference/spec/lexical",
      searchable: true,
    },
    {
      source: "docs/decisions/0001-rust-stage0.md",
      route: "design/decisions/rust-stage0",
      searchable: true,
    },
  ];
  const source =
    "# Chapter\n\nSee [the rule](../decisions/0001-rust-stage0.md#decision).\n\n```wzi\n// ../decisions/0001-rust-stage0.md\n```\n";
  const output = await transformMarkdown(
    "docs/spec/01-lexical.md",
    source,
    routes,
  );
  assert.match(
    output,
    /\.\.\/\.\.\/\.\.\/design\/decisions\/rust-stage0\/#decision/,
  );
  assert.match(output, /\/\/ \.\.\/decisions\/0001-rust-stage0\.md/);
  assert.doesNotMatch(output, /^# Chapter$/m);
  assert.match(output, /canonicalSource: "docs\/spec\/01-lexical\.md"/);
  assert.match(output, /slug: "reference\/spec\/lexical"/);
});

test("machine transformation keeps the title and targets Markdown twins", async () => {
  const routes = [
    {
      source: "docs/spec/01-lexical.md",
      route: "reference/spec/lexical",
      searchable: true,
    },
    {
      source: "docs/decisions/0001-rust-stage0.md",
      route: "design/decisions/rust-stage0",
      searchable: true,
    },
  ];
  const output = await transformMarkdown(
    "docs/spec/01-lexical.md",
    "# Chapter\n\nSee [the rule](../decisions/0001-rust-stage0.md#decision).\n",
    routes,
    { machine: true },
  );
  assert.match(output, /^# Chapter$/m);
  assert.match(
    output,
    /\.\.\/\.\.\/design\/decisions\/rust-stage0\.md#decision/,
  );
  assert.doesNotMatch(output, /^---$/m);
});

test("staging output has stable bytes for identical input", async () => {
  const temporary = await mkdtemp(path.join(os.tmpdir(), "wizzy-site-stage-"));
  try {
    const routes = [
      { source: "ROADMAP.md", route: "project/roadmap", searchable: true },
    ];
    const source = await readFile(
      path.resolve(temporary, "..", "..", "does-not-exist"),
      "utf8",
    ).catch(() => "# Roadmap\n\nOne source.\n");
    const first = await transformMarkdown("ROADMAP.md", source, routes);
    const second = await transformMarkdown("ROADMAP.md", source, routes);
    assert.equal(first, second);
  } finally {
    await rm(temporary, { recursive: true, force: true });
  }
});

test("embedded document titles cannot create a second page H1", async () => {
  const routes = [
    { source: "ROADMAP.md", route: "project/roadmap", searchable: true },
  ];
  const output = await transformMarkdown(
    "ROADMAP.md",
    "# Archive\n\nIntro.\n\n---\n\n# Original title\n\n## Original section\n",
    routes,
  );
  assert.doesNotMatch(output, /^# /m);
  assert.match(output, /^## Original title$/m);
  assert.match(output, /^## Original section$/m);
});

test("a repository directory without a README becomes a GitHub tree link", async () => {
  const routes = [
    { source: "ROADMAP.md", route: "project/roadmap", searchable: true },
  ];
  const output = await transformMarkdown(
    "ROADMAP.md",
    "# Roadmap\n\nSee the [acceptance programs](examples/v0.1/).\n",
    routes,
  );
  assert.match(
    output,
    /github\.com\/wizards-ecosystem\/wizards-ink\/tree\/main\/examples\/v0\.1/,
  );
  assert.doesNotMatch(output, /examples\/v0\.1\/README\.md/);
});

test("raw evidence Markdown keeps its repository link and bytes", async () => {
  const source =
    "docs/research/artifacts/compiler-local-gates-4c6a214/summary.md";
  const before = await readFile(path.join(repoRoot, source));
  const routes = await buildRouteManifest();
  for (const machine of [false, true]) {
    const output = await transformMarkdown(
      "ROADMAP.md",
      `# Roadmap\n\nSee [the retained evidence](${source}).\n`,
      routes,
      { machine },
    );
    assert.ok(
      output.includes(
        `https://github.com/wizards-ecosystem/wizards-ink/blob/main/${source}`,
      ),
    );
  }
  assert.deepEqual(await readFile(path.join(repoRoot, source)), before);
});

test("encoded Windows traversal cannot escape the repository", async () => {
  const routes = [
    { source: "ROADMAP.md", route: "project/roadmap", searchable: true },
  ];
  await assert.rejects(
    transformMarkdown(
      "ROADMAP.md",
      "# Roadmap\n\n[bad](docs%5c..%5cAGENTS.md)\n",
      routes,
    ),
    /forbidden path character/,
  );
});

test("reviewed aliases preserve stale canonical inbound anchors", async () => {
  const routes = [
    {
      source: "docs/formal/core.md",
      route: "design/formal/core",
      searchable: true,
      anchorAliases: [
        { alias: "8-stated-properties", target: "8-stated-propositions" },
      ],
    },
  ];
  const output = await transformMarkdown(
    "docs/formal/core.md",
    "# Core\n\n## 8. Stated propositions\n",
    routes,
  );
  assert.match(output, /id="8-stated-properties"/);
});
