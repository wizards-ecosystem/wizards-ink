import assert from "node:assert/strict";
import { createServer } from "node:http";
import { createHash } from "node:crypto";
import { mkdtemp, mkdir, readFile, rm, writeFile } from "node:fs/promises";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { finalizeMachineDocs } from "./finalize-machine-docs.mjs";
import { retainVersionSnapshots } from "./retain-version-snapshots.mjs";
import { documentationIdentity } from "./site-metadata.mjs";
import {
  validateSnapshotIndex,
  validateSnapshotManifest,
} from "./snapshot-manifest.mjs";

const releaseEnv = {
  SITE_PUBLIC: "0",
  WIZZY_DOCS_VERSION: "0.1.0",
  WIZZY_LANGUAGE_LEVEL: "0.1",
  WIZZY_SOURCE_COMMIT: "a".repeat(40),
};

test("public documentation identity fails closed on placeholders", () => {
  assert.equal(documentationIdentity({}).released, false);
  assert.equal(documentationIdentity(releaseEnv).released, true);
  assert.throws(
    () => documentationIdentity({ SITE_PUBLIC: "1" }),
    /requires WIZZY_DOCS_VERSION/,
  );
  assert.equal(
    documentationIdentity({ ...releaseEnv, WIZZY_LANGUAGE_LEVEL: "" }).released,
    false,
  );
});

test("a release snapshot records deterministic file hashes", async () => {
  const root = await mkdtemp(path.join(os.tmpdir(), "wizzy-doc-snapshot-"));
  try {
    const version = path.join(root, "versions", "0.1.0");
    await mkdir(version, { recursive: true });
    await writeFile(path.join(version, "llms.txt"), "release docs\n", "utf8");
    const first = await finalizeMachineDocs(root, releaseEnv);
    const firstManifest = await readFile(
      path.join(version, "manifest.json"),
      "utf8",
    );
    const second = await finalizeMachineDocs(root, releaseEnv);
    assert.deepEqual(first, second);
    assert.equal(
      firstManifest,
      await readFile(path.join(version, "manifest.json"), "utf8"),
    );
    assert.match(first.files["llms.txt"], /^[0-9a-f]{64}$/);
    await writeFile(path.join(version, "llms.txt"), "changed docs\n", "utf8");
    await assert.rejects(
      finalizeMachineDocs(root, releaseEnv),
      /refusing to overwrite immutable/,
    );
    assert.equal(
      await readFile(path.join(version, "manifest.json"), "utf8"),
      firstManifest,
    );
  } finally {
    await rm(root, { recursive: true, force: true });
  }
});

test("an existing version with different bytes is never overwritten", async () => {
  const root = await mkdtemp(path.join(os.tmpdir(), "wizzy-doc-immutable-"));
  const manifest = Buffer.from(
    JSON.stringify({
      schemaVersion: 1,
      toolchainVersion: "0.1.0",
      languageLevel: "0.1",
      sourceCommit: "a".repeat(40),
      files: { "llms.txt": "0".repeat(64) },
    }),
  );
  const index = Buffer.from(
    JSON.stringify({
      schemaVersion: 1,
      versions: [
        {
          version: "0.1.0",
          languageLevel: "0.1",
          sourceCommit: "a".repeat(40),
          manifest: "/versions/0.1.0/manifest.json",
        },
      ],
    }),
  );
  const server = createServer((request, response) => {
    response.statusCode = 200;
    response.end(request.url === "/versions/index.json" ? index : manifest);
  });
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  try {
    const version = path.join(root, "versions", "0.1.0");
    await mkdir(version, { recursive: true });
    await writeFile(path.join(root, "versions", "index.json"), index);
    await writeFile(path.join(version, "manifest.json"), "different\n", "utf8");
    const address = server.address();
    await assert.rejects(
      retainVersionSnapshots(new URL(`http://127.0.0.1:${address.port}`), root),
      /refusing to overwrite immutable documentation version/,
    );
  } finally {
    await new Promise((resolve, reject) =>
      server.close((error) => (error ? reject(error) : resolve())),
    );
    await rm(root, { recursive: true, force: true });
  }
});

test("snapshot records and payload maps require canonical identities", () => {
  const record = {
    version: "0.1.0",
    languageLevel: "0.1",
    sourceCommit: "a".repeat(40),
    manifest: "/versions/0.1.0/manifest.json",
  };
  const index = { schemaVersion: 1, versions: [record] };
  const manifest = {
    schemaVersion: 1,
    toolchainVersion: record.version,
    languageLevel: record.languageLevel,
    sourceCommit: record.sourceCommit,
    files: {
      "guides/first-project.md": "b".repeat(64),
      "llms.txt": "c".repeat(64),
    },
  };
  assert.equal(validateSnapshotIndex(index), index);
  assert.equal(validateSnapshotManifest(manifest, record), manifest);
  for (const change of [
    { version: "unreleased" },
    { manifest: "/versions/other/manifest.json" },
    { sourceCommit: "working-tree" },
    { languageLevel: "" },
  ]) {
    assert.throws(() =>
      validateSnapshotIndex({ ...index, versions: [{ ...record, ...change }] }),
    );
  }
  assert.throws(
    () => validateSnapshotIndex({ ...index, versions: [record, record] }),
    /duplicate/,
  );
  for (const change of [
    { languageLevel: "0.2" },
    { sourceCommit: "b".repeat(40) },
    { files: {} },
    { files: { "llms.txt": "missing" } },
    { files: { "manifest.json": "a".repeat(64) } },
    { files: { "guide.md": "a".repeat(64), "GUIDE.md": "b".repeat(64) } },
  ]) {
    assert.throws(() =>
      validateSnapshotManifest({ ...manifest, ...change }, record),
    );
  }
});

test("retention verifies all old-version bytes before adding the snapshot", async () => {
  const root = await mkdtemp(path.join(os.tmpdir(), "wizzy-doc-retain-"));
  const files = {
    "llms.txt": Buffer.from("old index\n"),
    "guides/intro.md": Buffer.from("old guide\n"),
  };
  const record = {
    version: "0.1.0",
    languageLevel: "0.1",
    sourceCommit: "a".repeat(40),
    manifest: "/versions/0.1.0/manifest.json",
  };
  const index = { schemaVersion: 1, versions: [record] };
  const manifest = {
    schemaVersion: 1,
    toolchainVersion: record.version,
    languageLevel: record.languageLevel,
    sourceCommit: record.sourceCommit,
    files: Object.fromEntries(
      Object.entries(files).map(([name, bytes]) => [
        name,
        createHash("sha256").update(bytes).digest("hex"),
      ]),
    ),
  };
  let corrupt = false;
  const server = createServer((request, response) => {
    if (request.url === "/versions/index.json")
      response.end(JSON.stringify(index));
    else if (request.url === record.manifest)
      response.end(JSON.stringify(manifest));
    else {
      const bytes = files[request.url.slice("/versions/0.1.0/".length)];
      if (!bytes) {
        response.statusCode = 404;
        response.end();
      } else response.end(corrupt ? Buffer.from("changed bytes") : bytes);
    }
  });
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  try {
    const origin = new URL(`http://127.0.0.1:${server.address().port}`);
    for (const name of ["valid", "changed"]) {
      const output = path.join(root, name);
      const current = path.join(output, "versions", "0.2.0");
      await mkdir(current, { recursive: true });
      await writeFile(path.join(current, "llms.txt"), "current docs\n");
      await finalizeMachineDocs(output, {
        ...releaseEnv,
        WIZZY_DOCS_VERSION: "0.2.0",
      });
      const before = await readFile(
        path.join(output, "versions", "index.json"),
      );
      corrupt = name === "changed";
      if (corrupt) {
        await assert.rejects(
          retainVersionSnapshots(origin, output),
          /published snapshot hash mismatch/,
        );
        assert.deepEqual(
          await readFile(path.join(output, "versions", "index.json")),
          before,
        );
        await assert.rejects(
          readFile(path.join(output, "versions", "0.1.0", "manifest.json")),
          { code: "ENOENT" },
        );
      } else {
        assert.equal(await retainVersionSnapshots(origin, output), 1);
        for (const [file, bytes] of Object.entries(files))
          assert.deepEqual(
            await readFile(path.join(output, "versions", "0.1.0", file)),
            bytes,
          );
        assert.equal(await retainVersionSnapshots(origin, output), 0);
      }
      assert.equal(
        await readFile(path.join(current, "llms.txt"), "utf8"),
        "current docs\n",
      );
    }
  } finally {
    await new Promise((resolve, reject) =>
      server.close((error) => (error ? reject(error) : resolve())),
    );
    await rm(root, { recursive: true, force: true });
  }
});
