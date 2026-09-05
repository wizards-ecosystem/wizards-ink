#!/usr/bin/env node

import { createHash } from "node:crypto";
import {
  lstat,
  mkdir,
  mkdtemp,
  readdir,
  readFile,
  rename,
  rm,
  writeFile,
} from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";
import {
  validateSnapshotIndex,
  validateSnapshotManifest,
} from "./snapshot-manifest.mjs";

const siteRoot = path.resolve(
  path.dirname(fileURLToPath(import.meta.url)),
  "..",
);
const dist = path.join(siteRoot, "dist");

function digest(bytes) {
  return createHash("sha256").update(bytes).digest("hex");
}

async function remoteBytes(origin, route, optional = false) {
  const response = await fetch(new URL(route, origin), {
    redirect: "error",
    signal: AbortSignal.timeout(30_000),
  });
  if (optional && response.status === 404) return undefined;
  if (!response.ok) throw new Error(`${route}: HTTP ${response.status}`);
  return Buffer.from(await response.arrayBuffer());
}

async function verifyExistingSnapshot(root, files) {
  const missing = new Map(files);
  const directories = new Set();
  for (const [name] of files) {
    const parts = name.split("/");
    for (let index = 1; index < parts.length; index++)
      directories.add(parts.slice(0, index).join("/"));
  }
  const pending = [""];
  while (pending.length) {
    const prefix = pending.pop();
    for (const entry of await readdir(path.join(root, prefix), {
      withFileTypes: true,
    })) {
      const name = prefix ? `${prefix}/${entry.name}` : entry.name;
      if (entry.isDirectory() && directories.delete(name)) {
        pending.push(name);
      } else if (entry.isFile() && missing.has(name)) {
        const bytes = await readFile(path.join(root, name));
        if (!bytes.equals(missing.get(name)))
          throw new Error(
            `refusing to overwrite existing snapshot file ${name}`,
          );
        missing.delete(name);
      } else {
        throw new Error(`unexpected existing snapshot path ${name}`);
      }
    }
  }
  if (missing.size)
    throw new Error("refusing to overwrite an incomplete existing snapshot");
}

async function commitSnapshot(root, record, files, index) {
  const existingName = (await readdir(path.join(root, "versions"))).find(
    (name) => name.toLowerCase() === record.version.toLowerCase(),
  );
  if (existingName && existingName !== record.version)
    throw new Error("aliased existing snapshot version");
  const versionRoot = path.join(root, "versions", record.version);
  const existing = await lstat(versionRoot).catch((error) => {
    if (error.code !== "ENOENT") throw error;
  });
  if (existing) {
    if (!existing.isDirectory())
      throw new Error("existing snapshot must be a directory");
    await verifyExistingSnapshot(versionRoot, files);
  }
  const staging = await mkdtemp(
    path.join(path.dirname(path.resolve(root)), ".wizzy-snapshot-"),
  );
  try {
    if (!existing) {
      const stagedVersion = path.join(staging, "version");
      await mkdir(stagedVersion);
      for (const [name, bytes] of files) {
        const target = path.join(stagedVersion, ...name.split("/"));
        await mkdir(path.dirname(target), { recursive: true });
        await writeFile(target, bytes, { flag: "wx", flush: true });
      }
      await rename(stagedVersion, versionRoot);
    }
    const stagedIndex = path.join(staging, "index.json");
    await writeFile(stagedIndex, `${JSON.stringify(index, null, 2)}\n`, {
      flag: "wx",
      flush: true,
    });
    await rename(stagedIndex, path.join(root, "versions", "index.json"));
  } finally {
    await rm(staging, { recursive: true, force: true });
  }
}

export async function retainVersionSnapshots(origin, root = dist) {
  const remoteIndexBytes = await remoteBytes(
    origin,
    "/versions/index.json",
    true,
  );
  if (!remoteIndexBytes) return 0;
  const remoteIndex = validateSnapshotIndex(
    JSON.parse(remoteIndexBytes.toString("utf8")),
  );
  const localIndexPath = path.join(root, "versions", "index.json");
  const localIndex = validateSnapshotIndex(
    JSON.parse(await readFile(localIndexPath, "utf8")),
  );
  const localVersions = new Map(
    localIndex.versions.map((item) => [item.version, item]),
  );
  for (const remote of remoteIndex.versions) {
    const local = localIndex.versions.find(
      (record) => record.version.toLowerCase() === remote.version.toLowerCase(),
    );
    if (local && local.version !== remote.version)
      throw new Error("aliased snapshot version");
  }
  let retained = 0;

  for (const record of remoteIndex.versions) {
    const manifestBytes = await remoteBytes(origin, record.manifest);
    const manifest = validateSnapshotManifest(
      JSON.parse(manifestBytes.toString("utf8")),
      record,
    );
    const local = localVersions.get(record.version);
    if (local) {
      if (
        local.languageLevel !== record.languageLevel ||
        local.sourceCommit !== record.sourceCommit ||
        local.manifest !== record.manifest
      ) {
        throw new Error(
          `refusing to change immutable documentation identity ${record.version}`,
        );
      }
      const localManifest = await readFile(
        path.join(root, "versions", record.version, "manifest.json"),
      );
      if (!localManifest.equals(manifestBytes)) {
        throw new Error(
          `refusing to overwrite immutable documentation version ${record.version}`,
        );
      }
      continue;
    }

    const files = [];
    for (const [name, expected] of Object.entries(manifest.files)) {
      const bytes = await remoteBytes(
        origin,
        `/versions/${record.version}/${name}`,
      );
      if (digest(bytes) !== expected) {
        throw new Error(
          `published snapshot hash mismatch: ${record.version}/${name}`,
        );
      }
      files.push([name, bytes]);
    }
    files.push(["manifest.json", manifestBytes]);
    localVersions.set(record.version, record);
    localIndex.versions = [...localVersions.values()].sort((left, right) =>
      left.version.localeCompare(right.version),
    );
    await commitSnapshot(root, record, files, localIndex);
    retained += 1;
  }

  return retained;
}

const originIndex = process.argv.indexOf("--origin");
if (originIndex !== -1) {
  const origin = process.argv[originIndex + 1];
  if (!origin) throw new Error("--origin needs an HTTPS origin");
  const parsed = new URL(origin);
  if (parsed.protocol !== "https:")
    throw new Error("snapshot origin must use HTTPS");
  process.stdout.write(
    `retained ${await retainVersionSnapshots(parsed)} prior snapshots\n`,
  );
}
