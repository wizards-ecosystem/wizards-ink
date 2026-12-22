import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { test } from "node:test";
import { documentationIdentity, sitePublicDocs } from "./site-metadata.mjs";
import { assertPublicWebArtifact } from "./public-web-artifact.mjs";

test("website publication cannot claim release identity", () => {
  const env = { SITE_PUBLIC: "docs" };
  assert.ok(sitePublicDocs(env));
  assert.equal(documentationIdentity(env).released, false);
  for (const key of [
    "WIZZY_DOCS_VERSION",
    "WIZZY_LANGUAGE_LEVEL",
    "WIZZY_SOURCE_COMMIT",
  ])
    assert.throws(
      () => documentationIdentity({ ...env, [key]: "fake" }),
      /cannot declare/,
    );
  assert.throws(() => documentationIdentity({ SITE_PUBLIC: "1" }), /requires/);
});

test("public docs retain evidence links but reject private payloads and binary packages", () => {
  assert.doesNotThrow(() =>
    assertPublicWebArtifact(
      "design/decisions/index.html",
      "https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/runtime.md",
    ),
  );
  assert.doesNotThrow(() =>
    assertPublicWebArtifact(
      "design/os-userland.md",
      "https://github.com/wizards-ecosystem/wizards-ink/blob/main/scripts/os_handoff_gate.py",
    ),
  );
  assert.throws(
    () => assertPublicWebArtifact("versions/index.json", "{}"),
    /release output/,
  );
  assert.throws(
    () => assertPublicWebArtifact("wzi-fake-linux.tar.gz", ""),
    /release output/,
  );
  assert.throws(
    () => assertPublicWebArtifact("index.html", "-----BEGIN PRIVATE KEY-----"),
    /credential/,
  );
  assert.throws(
    () =>
      assertPublicWebArtifact(
        "llms-full.txt",
        "https://github.com/wizards-ecosystem/wizards-ink/tree/handoff/internal",
      ),
    /handoff/,
  );
});

test("published download rows match the release workflow", async () => {
  const workflow = await readFile(
    new URL("../../.github/workflows/release.yml", import.meta.url),
    "utf8",
  );
  const page = await readFile(
    new URL("../src/content/docs/downloads/index.mdx", import.meta.url),
    "utf8",
  );
  const targets = [...workflow.matchAll(/^\s*- target: ([a-z0-9_-]+)$/gm)]
    .map((match) => match[1])
    .sort();
  const listed = [
    ...page.matchAll(
      /\x60([a-z0-9_]+-(?:unknown-linux|apple-darwin|pc-windows)[a-z0-9-]*)\x60/g,
    ),
  ]
    .map((match) => match[1])
    .sort();
  assert.deepEqual(listed, targets);
  assert.notEqual(listed.length, 0);
});
