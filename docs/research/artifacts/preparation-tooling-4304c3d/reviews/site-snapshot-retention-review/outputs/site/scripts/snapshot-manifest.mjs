import assert from "node:assert/strict";

const numericIdentifier = "(?:0|[1-9][0-9]*)";
const prereleaseIdentifier = `(?:${numericIdentifier}|[0-9]*[A-Za-z-][0-9A-Za-z-]*)`;
export const versionPattern = new RegExp(
  `^${numericIdentifier}\\.${numericIdentifier}\\.${numericIdentifier}` +
    `(?:-${prereleaseIdentifier}(?:\\.${prereleaseIdentifier})*)?` +
    "(?:\\+[0-9A-Za-z-]+(?:\\.[0-9A-Za-z-]+)*)?$",
);
export const languagePattern = /^[0-9A-Za-z.-]+$/;
export const commitPattern = /^[0-9a-f]{40}$/;
const digestPattern = /^[0-9a-f]{64}$/;

function object(value) {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

export function validateSnapshotRecord(record) {
  assert.ok(object(record), "snapshot record must be an object");
  assert.ok(
    typeof record.version === "string" && versionPattern.test(record.version),
    "invalid snapshot version",
  );
  assert.ok(
    typeof record.languageLevel === "string" &&
      languagePattern.test(record.languageLevel) &&
      record.languageLevel !== "unreleased",
    "invalid snapshot language level",
  );
  assert.ok(
    typeof record.sourceCommit === "string" &&
      commitPattern.test(record.sourceCommit),
    "invalid snapshot source commit",
  );
  assert.equal(
    record.manifest,
    `/versions/${record.version}/manifest.json`,
    "snapshot manifest route must match its version",
  );
  return record;
}

export function validateSnapshotIndex(index) {
  assert.ok(
    object(index) && index.schemaVersion === 1 && Array.isArray(index.versions),
    "invalid snapshot index",
  );
  const versions = new Set();
  for (const record of index.versions) {
    validateSnapshotRecord(record);
    const key = record.version.toLowerCase();
    assert.ok(!versions.has(key), "duplicate or aliased snapshot version");
    versions.add(key);
  }
  return index;
}

export function validateSnapshotManifest(manifest, record) {
  validateSnapshotRecord(record);
  assert.ok(
    object(manifest) && manifest.schemaVersion === 1 && object(manifest.files),
    "invalid snapshot manifest",
  );
  assert.equal(
    manifest.toolchainVersion,
    record.version,
    "snapshot version mismatch",
  );
  assert.equal(
    manifest.languageLevel,
    record.languageLevel,
    "snapshot language level mismatch",
  );
  assert.equal(
    manifest.sourceCommit,
    record.sourceCommit,
    "snapshot source commit mismatch",
  );
  const files = Object.keys(manifest.files);
  assert.ok(files.length > 0, "empty snapshot manifest");
  const prefixes = new Map();
  const names = new Set(files);
  for (const name of files) {
    const parts = name.split("/");
    assert.notEqual(
      parts[0].toLowerCase(),
      "manifest.json",
      "snapshot manifest path is reserved",
    );
    for (let index = 0; index < parts.length; index++) {
      const part = parts[index];
      assert.ok(
        /^[A-Za-z0-9_.-]+$/.test(part) &&
          part !== "." &&
          part !== ".." &&
          !part.endsWith(".") &&
          !/^(con|prn|aux|nul|com[0-9]|lpt[0-9])(?:\.|$)/i.test(part),
        "unsafe snapshot path",
      );
      const prefix = parts.slice(0, index + 1).join("/");
      const key = prefix.toLowerCase();
      assert.ok(
        !prefixes.has(key) || prefixes.get(key) === prefix,
        "aliased snapshot path",
      );
      assert.ok(
        index === parts.length - 1 || !names.has(prefix),
        "snapshot file is also a directory",
      );
      prefixes.set(key, prefix);
    }
    assert.ok(
      typeof manifest.files[name] === "string" &&
        digestPattern.test(manifest.files[name]),
      "invalid snapshot file digest",
    );
  }
  return manifest;
}
