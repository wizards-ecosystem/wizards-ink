import assert from "node:assert/strict";
import { createServer } from "node:http";
import { createHash } from "node:crypto";
import {
  lstat,
  mkdtemp,
  mkdir,
  readdir,
  readFile,
  rename,
  rm,
  utimes,
  writeFile,
} from "node:fs/promises";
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

test("release identities share the complete SemVer contract", () => {
  for (const version of [
    "0.0.0",
    "1.2.3-rc.1+build.007",
    "1.2.3+007",
    "1.2.3-0",
    "1.2.3-01a.--",
  ]) {
    assert.equal(
      documentationIdentity({ ...releaseEnv, WIZZY_DOCS_VERSION: version })
        .released,
      true,
      version,
    );
    validateSnapshotIndex({
      schemaVersion: 1,
      versions: [
        {
          version,
          languageLevel: releaseEnv.WIZZY_LANGUAGE_LEVEL,
          sourceCommit: releaseEnv.WIZZY_SOURCE_COMMIT,
          manifest: `/versions/${version}/manifest.json`,
        },
      ],
    });
  }
  for (const version of [
    "01.2.3",
    "1.02.3",
    "1.2.03",
    "1.2.3-01",
    "1.2.3-rc.01",
    "1.2.3-",
    "1.2.3+",
    "1.2.3-rc.",
    "1.2.3+build.",
    "1.2.3-rc..1",
    "1.2.3+build..1",
    "1.2.3-rc_1",
    "1.2.3\n",
  ]) {
    assert.equal(
      documentationIdentity({ ...releaseEnv, WIZZY_DOCS_VERSION: version })
        .released,
      false,
      version,
    );
    assert.throws(
      () =>
        validateSnapshotIndex({
          schemaVersion: 1,
          versions: [
            {
              version,
              languageLevel: releaseEnv.WIZZY_LANGUAGE_LEVEL,
              sourceCommit: releaseEnv.WIZZY_SOURCE_COMMIT,
              manifest: `/versions/${version}/manifest.json`,
            },
          ],
        }),
      /invalid snapshot version/,
    );
  }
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
    { files: { "manifest.json/guide.md": "a".repeat(64) } },
    { files: { "MANIFEST.JSON/guide.md": "a".repeat(64) } },
    { files: { "guide.md": "a".repeat(64), "GUIDE.md": "b".repeat(64) } },
    { files: { guides: "a".repeat(64), "guides/intro.md": "b".repeat(64) } },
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
      } else
        response.end(
          corrupt && request.url.endsWith("guides/intro.md")
            ? Buffer.from("changed bytes")
            : bytes,
        );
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
        await assert.rejects(lstat(path.join(output, "versions", "0.1.0")), {
          code: "ENOENT",
        });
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

function publishedSnapshot(version) {
  const record = {
    version,
    languageLevel: "0.1",
    sourceCommit: "a".repeat(40),
    manifest: `/versions/${version}/manifest.json`,
  };
  const files = {
    "llms.txt": Buffer.from(`index for ${version}\n`),
    "guides/intro.md": Buffer.from(`guide for ${version}\n`),
  };
  const manifest = Buffer.from(
    JSON.stringify({
      schemaVersion: 1,
      toolchainVersion: version,
      languageLevel: record.languageLevel,
      sourceCommit: record.sourceCommit,
      files: Object.fromEntries(
        Object.entries(files).map(([name, bytes]) => [
          name,
          createHash("sha256").update(bytes).digest("hex"),
        ]),
      ),
    }),
  );
  return { record, files, manifest };
}

async function retentionFixture(t, snapshots, beforeResponse = async () => {}) {
  const parent = await mkdtemp(path.join(os.tmpdir(), "wizzy-doc-retry-"));
  t.after(() => rm(parent, { recursive: true, force: true }));
  const root = path.join(parent, "dist");
  const current = path.join(root, "versions", "0.2.0");
  await mkdir(current, { recursive: true });
  await writeFile(path.join(current, "llms.txt"), "current docs\n");
  await finalizeMachineDocs(root, {
    ...releaseEnv,
    WIZZY_DOCS_VERSION: "0.2.0",
  });
  const responses = new Map([
    [
      "/versions/index.json",
      Buffer.from(
        JSON.stringify({
          schemaVersion: 1,
          versions: snapshots.map(({ record }) => record),
        }),
      ),
    ],
  ]);
  for (const { record, files, manifest } of snapshots) {
    responses.set(record.manifest, manifest);
    for (const [name, bytes] of Object.entries(files))
      responses.set(`/versions/${record.version}/${name}`, bytes);
  }
  const server = createServer(async (request, response) => {
    try {
      await beforeResponse(request.url);
      const bytes = responses.get(request.url);
      response.statusCode = bytes ? 200 : 404;
      response.end(bytes);
    } catch (error) {
      response.statusCode = 500;
      response.end(String(error));
    }
  });
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  t.after(
    () =>
      new Promise((resolve, reject) =>
        server.close((error) => (error ? reject(error) : resolve())),
      ),
  );
  return {
    root,
    parent,
    responses,
    origin: new URL(`http://127.0.0.1:${server.address().port}`),
  };
}

test("each retained version survives a later download failure and retry", async (t) => {
  const first = publishedSnapshot("0.1.0");
  const second = publishedSnapshot("0.1.1");
  const { root, parent, responses, origin } = await retentionFixture(t, [
    first,
    second,
  ]);
  responses.delete(second.record.manifest);
  await assert.rejects(retainVersionSnapshots(origin, root), /HTTP 404/);
  const indexPath = path.join(root, "versions", "index.json");
  const retainedIndex = JSON.parse(await readFile(indexPath, "utf8"));
  assert.deepEqual(
    retainedIndex.versions.map(({ version }) => version),
    ["0.1.0", "0.2.0"],
  );
  assert.deepEqual(
    await readFile(path.join(root, "versions", "0.1.0", "manifest.json")),
    first.manifest,
  );
  await assert.rejects(lstat(path.join(root, "versions", "0.1.1")), {
    code: "ENOENT",
  });
  responses.set(second.record.manifest, second.manifest);
  assert.equal(await retainVersionSnapshots(origin, root), 1);
  assert.equal(await retainVersionSnapshots(origin, root), 0);
  assert.deepEqual(
    JSON.parse(await readFile(indexPath, "utf8")).versions.map(
      ({ version }) => version,
    ),
    ["0.1.0", "0.1.1", "0.2.0"],
  );
  for (const { record, files, manifest } of [first, second]) {
    for (const [name, bytes] of [
      ...Object.entries(files),
      ["manifest.json", manifest],
    ])
      assert.deepEqual(
        await readFile(path.join(root, "versions", record.version, name)),
        bytes,
      );
  }
  assert.deepEqual(await readdir(parent), ["dist"]);
});

test("an index write failure retries only an exact complete snapshot", async (t) => {
  const snapshot = publishedSnapshot("0.1.0");
  let blockIndex = true;
  const fixture = await retentionFixture(t, [snapshot], async (route) => {
    if (blockIndex && route === snapshot.record.manifest) {
      blockIndex = false;
      await rename(indexPath, backupPath);
      await mkdir(indexPath);
    }
  });
  const { root, parent, origin } = fixture;
  const indexPath = path.join(root, "versions", "index.json");
  const backupPath = path.join(parent, "index-before.json");
  const before = await readFile(indexPath);
  await assert.rejects(retainVersionSnapshots(origin, root), (error) =>
    ["EISDIR", "EPERM", "EEXIST", "ENOTDIR"].includes(error.code),
  );
  assert.deepEqual(await readFile(backupPath), before);
  await rm(indexPath, { recursive: true });
  await rename(backupPath, indexPath);
  const versionRoot = path.join(root, "versions", snapshot.record.version);
  assert.deepEqual(
    await readFile(path.join(versionRoot, "manifest.json")),
    snapshot.manifest,
  );
  const payload = path.join(versionRoot, "llms.txt");
  await writeFile(payload, "local changes\n");
  await assert.rejects(
    retainVersionSnapshots(origin, root),
    /refusing to overwrite existing snapshot file/,
  );
  assert.equal(await readFile(payload, "utf8"), "local changes\n");
  assert.deepEqual(await readFile(indexPath), before);
  await rm(payload);
  await assert.rejects(
    retainVersionSnapshots(origin, root),
    /incomplete existing snapshot/,
  );
  assert.deepEqual(await readFile(indexPath), before);
  await writeFile(payload, snapshot.files["llms.txt"]);
  const extra = path.join(versionRoot, "extra.txt");
  await writeFile(extra, "unlisted bytes\n");
  await assert.rejects(
    retainVersionSnapshots(origin, root),
    /unexpected existing snapshot path/,
  );
  assert.equal(await readFile(extra, "utf8"), "unlisted bytes\n");
  assert.deepEqual(await readFile(indexPath), before);
  await rm(extra);
  const oldTime = new Date("2000-01-01T00:00:00Z");
  await utimes(payload, oldTime, oldTime);
  assert.equal(await retainVersionSnapshots(origin, root), 1);
  assert.equal(
    (await lstat(payload)).mtime.toISOString(),
    oldTime.toISOString(),
  );
  assert.deepEqual(await readFile(payload), snapshot.files["llms.txt"]);
  assert.deepEqual(await readdir(parent), ["dist"]);
  assert.equal(await retainVersionSnapshots(origin, root), 0);
});

test("an unindexed version cannot alias a different directory spelling", async (t) => {
  const snapshot = publishedSnapshot("0.1.0-rc.1");
  const { root, origin } = await retentionFixture(t, [snapshot]);
  const alias = path.join(root, "versions", "0.1.0-RC.1");
  await mkdir(alias);
  const indexPath = path.join(root, "versions", "index.json");
  const before = await readFile(indexPath);
  await assert.rejects(
    retainVersionSnapshots(origin, root),
    /aliased existing snapshot version/,
  );
  assert.deepEqual(await readFile(indexPath), before);
  assert.deepEqual(await readdir(alias), []);
});
