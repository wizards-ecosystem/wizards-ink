#!/usr/bin/env node

import { createHash } from "node:crypto";
import { readFile, readdir, writeFile } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { documentationIdentity } from "./site-metadata.mjs";
import {
  validateSnapshotIndex,
  validateSnapshotManifest,
} from "./snapshot-manifest.mjs";

const siteRoot = path.resolve(
  path.dirname(fileURLToPath(import.meta.url)),
  "..",
);
const dist = path.join(siteRoot, "dist");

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
  return files.sort();
}

function digest(bytes) {
  return createHash("sha256").update(bytes).digest("hex");
}

async function optionalFile(file) {
  try {
    return await readFile(file, "utf8");
  } catch (error) {
    if (error.code === "ENOENT") return undefined;
    throw error;
  }
}

export async function finalizeMachineDocs(root = dist, env = process.env) {
  const identity = documentationIdentity(env);
  if (!identity.released) return undefined;
  const versionRoot = path.join(root, "versions", identity.version);
  const files = (await filesBelow(versionRoot)).filter(
    (file) => file !== "manifest.json",
  );
  const hashes = {};
  for (const file of files) {
    hashes[file] = digest(
      await readFile(path.join(versionRoot, ...file.split("/"))),
    );
  }
  const manifest = {
    schemaVersion: 1,
    toolchainVersion: identity.version,
    languageLevel: identity.languageLevel,
    sourceCommit: identity.sourceCommit,
    files: hashes,
  };
  const indexPath = path.join(root, "versions", "index.json");
  const existing = validateSnapshotIndex(
    JSON.parse(
      (await optionalFile(indexPath)) ?? '{"schemaVersion":1,"versions":[]}',
    ),
  );
  const record = {
    version: identity.version,
    languageLevel: identity.languageLevel,
    sourceCommit: identity.sourceCommit,
    manifest: `/versions/${identity.version}/manifest.json`,
  };
  validateSnapshotManifest(manifest, record);
  const manifestPath = path.join(versionRoot, "manifest.json");
  const encoded = `${JSON.stringify(manifest, null, 2)}\n`;
  const previous = await optionalFile(manifestPath);
  if (previous !== undefined && previous !== encoded) {
    throw new Error(
      `refusing to overwrite immutable documentation version ${identity.version}`,
    );
  }
  const previousRecord = existing.versions.find(
    (item) => item.version.toLowerCase() === identity.version.toLowerCase(),
  );
  if (
    previousRecord &&
    Object.keys(record).some((key) => record[key] !== previousRecord[key])
  ) {
    throw new Error(
      `refusing to change immutable documentation identity ${identity.version}`,
    );
  }
  existing.versions = [
    ...existing.versions.filter((item) => item.version !== identity.version),
    record,
  ].sort((left, right) => left.version.localeCompare(right.version));
  await writeFile(manifestPath, encoded, "utf8");
  await writeFile(indexPath, `${JSON.stringify(existing, null, 2)}\n`, "utf8");
  return manifest;
}

const isMain =
  process.argv[1] &&
  import.meta.url === pathToFileURL(path.resolve(process.argv[1])).href;
if (isMain) await finalizeMachineDocs();
