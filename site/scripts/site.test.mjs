import assert from "node:assert/strict";
import { readFile, readdir } from "node:fs/promises";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { createHighlighter } from "shiki";
import {
  authorityArtifacts,
  diagnosticExamples,
  runnableExamples,
} from "../examples-manifest.mjs";
import { canonicalWatchPaths } from "./docs-integration.mjs";
import {
  normalizedBase,
  repoRoot,
  repositoryFiles,
} from "./route-manifest.mjs";
import { sitePublic, socialCard } from "./site-metadata.mjs";

const siteRoot = path.resolve(
  path.dirname(fileURLToPath(import.meta.url)),
  "..",
);
const authoredRoot = path.join(siteRoot, "src");

async function filesBelow(directory) {
  const files = [];
  for (const entry of await readdir(directory, { withFileTypes: true })) {
    const target = path.join(directory, entry.name);
    if (entry.isDirectory()) files.push(...(await filesBelow(target)));
    else if (entry.isFile()) files.push(target);
  }
  return files;
}

test("every displayed example has canonical source and verified artifacts", async () => {
  const component = await readFile(
    path.join(authoredRoot, "components", "WizzyExample.astro"),
    "utf8",
  );
  for (const example of runnableExamples) {
    const source = path.join(
      repoRoot,
      "examples",
      "site",
      `${example.name}.wzi`,
    );
    const expected = path.join(
      repoRoot,
      "examples",
      "site",
      "expected",
      `${example.name}.stdout`,
    );
    await Promise.all([readFile(source), readFile(expected)]);
    assert.match(
      component,
      new RegExp(`\\b${example.name.replaceAll("_", "[_A-Za-z]*")}\\b`),
    );
  }
  for (const example of diagnosticExamples) {
    await Promise.all([
      readFile(path.join(repoRoot, "examples", "site", example.path)),
      readFile(path.join(repoRoot, "examples", "site", example.artifact)),
    ]);
    assert.match(component, new RegExp(`\\b${example.name}\\b`));
  }
  await Promise.all(
    Object.values(authorityArtifacts).map((artifact) =>
      readFile(path.join(repoRoot, "examples", "site", artifact)),
    ),
  );
});

test("BASE_PATH must be a URL path", () => {
  assert.equal(normalizedBase(undefined), "/");
  assert.equal(normalizedBase("/"), "/");
  assert.equal(normalizedBase("wizards-ink"), "/wizards-ink");
  assert.equal(normalizedBase("/wizards-ink/"), "/wizards-ink");
  for (const mangled of ["C:/Program Files/Git/wizards-ink", "/a b", "//"]) {
    assert.throws(() => normalizedBase(mangled), /BASE_PATH/);
  }
});

test("publication switches indexing and the preview-card format", () => {
  assert.equal(sitePublic({}), false);
  assert.equal(sitePublic({ SITE_PUBLIC: "0" }), false);
  assert.equal(sitePublic({ SITE_PUBLIC: "1" }), true);
  assert.throws(() => sitePublic({ SITE_PUBLIC: "true" }), /SITE_PUBLIC/);
  assert.equal(socialCard(false).type, "image/svg+xml");
  assert.equal(socialCard(true).file, "social-card.png");
  assert.equal(socialCard(true).type, "image/png");
});

test("canonical watch inputs include every mapped source family", () => {
  const watched = canonicalWatchPaths();
  for (const required of [
    path.join(repoRoot, "docs"),
    path.join(repoRoot, "benchmarks", "memory"),
    path.join(repoRoot, "examples", "site"),
    path.join(repoRoot, "ROADMAP.md"),
    path.join(repoRoot, "CONTRIBUTING.md"),
  ]) {
    assert.ok(
      watched.includes(required),
      `missing dev watcher input: ${required}`,
    );
  }
});

// Records and quoted fences are exempt: docs/launch/positioning.md, Voice.
test("published copy does not use em dashes", async () => {
  const extensions = new Set([
    ".astro",
    ".css",
    ".js",
    ".json",
    ".md",
    ".mdx",
    ".mjs",
    ".svg",
    ".ts",
  ]);
  const ignored = [
    `${path.sep}content${path.sep}docs${path.sep}canonical${path.sep}`,
    `${path.sep}generated${path.sep}`,
  ];
  const record = [
    path.join("docs", "decisions"),
    path.join("docs", "spec", "prelude-inventory.md"),
  ];
  const staged = [
    path.join(repoRoot, "docs"),
    path.join(repoRoot, "benchmarks", "memory"),
  ];
  const authored = (await filesBelow(authoredRoot)).filter(
    (file) => !ignored.some((part) => file.includes(part)),
  );
  const repository = [
    path.join(repoRoot, "README.md"),
    path.join(repoRoot, "ROADMAP.md"),
    path.join(repoRoot, "STATUS.md"),
    path.join(repoRoot, "CONTRIBUTING.md"),
  ];
  const listed = repositoryFiles().map((file) => path.join(repoRoot, file));
  for (const root of staged)
    repository.push(
      ...listed.filter((file) => file.startsWith(root + path.sep)),
    );

  const checked = [...authored, ...repository].filter(
    (file) =>
      extensions.has(path.extname(file)) &&
      !record.some((part) => path.relative(repoRoot, file).startsWith(part)),
  );
  assert.ok(checked.length > 50, `too few files checked: ${checked.length}`);
  for (const file of checked) {
    const prose = (await readFile(file, "utf8")).replace(
      /^```[\s\S]*?^```/gm,
      "",
    );
    assert.doesNotMatch(prose, /\u2014/, path.relative(repoRoot, file));
  }
});

test("the wzi grammar emits scopes for representative current syntax", async (context) => {
  const grammar = JSON.parse(
    await readFile(
      path.join(authoredRoot, "languages", "wzi.tmLanguage.json"),
      "utf8",
    ),
  );
  const source = await readFile(
    path.join(authoredRoot, "languages", "fixtures", "highlighting.wzi"),
    "utf8",
  );
  assert.equal(grammar.name, "wzi");
  assert.equal(grammar.scopeName, "source.wzi");

  const highlighter = await createHighlighter({
    langs: [grammar],
    themes: ["github-dark"],
  });
  context.after(() => highlighter.dispose());
  const result = highlighter.codeToTokens(source, {
    lang: "wzi",
    theme: "github-dark",
    includeExplanation: true,
  });
  const sourceLines = source.split(/\r?\n/);

  function tokensOnLine(fragment) {
    const line = sourceLines.findIndex((candidate) =>
      candidate.includes(fragment),
    );
    assert.notEqual(line, -1, `fixture line not found: ${fragment}`);
    return result.tokens[line];
  }

  function segments(token) {
    if (!token.explanation?.length)
      return [{ content: token.content, scopes: [] }];
    return token.explanation.map((item) => ({
      content: item.content,
      scopes: (item.scopes ?? []).map((scope) => scope.scopeName),
    }));
  }

  function assertScoped(line, content, scope) {
    const segment = tokensOnLine(line)
      .flatMap(segments)
      .find(
        (candidate) =>
          candidate.content === content || candidate.content.trim() === content,
      );
    assert.ok(
      segment,
      `token ${JSON.stringify(content)} not emitted on ${JSON.stringify(line)}`,
    );
    assert.ok(
      segment.scopes.includes(scope),
      `${content} scopes: ${segment.scopes.join(", ")}`,
    );
  }

  function assertNotScoped(line, content, scope) {
    const matches = tokensOnLine(line)
      .flatMap(segments)
      .filter(
        (candidate) =>
          candidate.content === content || candidate.content.trim() === content,
      );
    assert.ok(
      matches.length,
      `token ${JSON.stringify(content)} not emitted on ${JSON.stringify(line)}`,
    );
    assert.ok(
      matches.every((candidate) => !candidate.scopes.includes(scope)),
      `${content} unexpectedly included ${scope}`,
    );
  }

  assertScoped(
    "/// A lexical",
    "/// A lexical-highlighting fixture, not a public runnable example.",
    "comment.line.documentation.wzi",
  );
  assertScoped("value: T", "T", "support.type.wzi");
  assertScoped("value: T?", "?", "keyword.operator.wzi");
  assertScoped("value ?? fallback", "??", "keyword.operator.wzi");
  assertScoped("uses fs.read,", "fs.read", "entity.name.namespace.effect.wzi");
  assertScoped("        io", "io", "entity.name.namespace.effect.wzi");
  assertScoped('raw"{{not_a_hole}}"', "raw", "string.quoted.double.raw.wzi");
  assertScoped('"{{escaped}}"', "{{", "constant.character.escape.brace.wzi");
  assertScoped('"{{{price}}}"', "price", "meta.interpolation.wzi");
  assertScoped("items.map(fn(item) { item })", "item", "meta.block.wzi");
  assertScoped("{price:.2}", ":.2", "meta.format-spec.wzi");
  assertScoped("uses (fs.read, io)", "io", "entity.name.namespace.effect.wzi");
  assertNotScoped(
    "    value: Int",
    "value",
    "entity.name.namespace.effect.wzi",
  );
  assertNotScoped(
    "uses io = callback",
    "callback",
    "entity.name.namespace.effect.wzi",
  );
  assertScoped("    ???", "???", "constant.other.typed-hole.wzi");

  const invalid = highlighter.codeToTokens(
    "let n = 0x10\nlet shifted = n << 2\nlet xor = n ^ 1\n",
    {
      lang: "wzi",
      theme: "github-dark",
      includeExplanation: true,
    },
  );
  const invalidTokens = invalid.tokens.flat().flatMap(segments);
  assert.ok(
    !invalidTokens.some(
      (token) =>
        token.content === "0x10" &&
        token.scopes.includes("constant.numeric.wzi"),
    ),
  );
  for (const operator of ["<<", "^"]) {
    const token = invalidTokens.find(
      (candidate) => candidate.content === operator,
    );
    assert.ok(token, `missing closed operator token ${operator}`);
    assert.ok(token.scopes.includes("invalid.illegal.closed-operator.wzi"));
  }
});
