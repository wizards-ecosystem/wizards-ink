#!/usr/bin/env node

import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFile } from "node:fs/promises";
import path from "node:path";
import { pathToFileURL } from "node:url";
import { parseArgs } from "node:util";
import {
  validateSnapshotIndex,
  validateSnapshotManifest,
  validateSnapshotRecord,
} from "./snapshot-manifest.mjs";

function digest(bytes) {
  return createHash("sha256").update(bytes).digest("hex");
}

function originUrl(value, tls = true) {
  const url = new URL(value);
  assert.ok(
    (tls
      ? url.protocol === "https:"
      : ["http:", "https:"].includes(url.protocol)) &&
      !url.username &&
      !url.password &&
      url.pathname === "/" &&
      !url.search &&
      !url.hash,
    "deployment origin must be an origin-only URL" + (tls ? " using TLS" : ""),
  );
  return url;
}

async function checkedArtifact(config) {
  assert.ok(config.artifactRoot, "--artifact-root is required");
  const record = validateSnapshotRecord({
    version: config.version,
    languageLevel: config.languageLevel,
    sourceCommit: config.sourceCommit,
    manifest: `/versions/${config.version}/manifest.json`,
  });
  const root = path.resolve(config.artifactRoot);
  const indexBytes = await readFile(path.join(root, "versions", "index.json"));
  const index = validateSnapshotIndex(JSON.parse(indexBytes));
  const entry = index.versions.find(
    (entry) => entry.version === record.version,
  );
  assert.ok(
    entry,
    "requested version is missing from the local artifact index",
  );
  for (const key of Object.keys(record)) {
    assert.equal(entry[key], record[key], `local snapshot ${key} mismatch`);
  }
  const versionRoot = path.join(root, "versions", record.version);
  const manifestBytes = await readFile(path.join(versionRoot, "manifest.json"));
  const manifest = validateSnapshotManifest(JSON.parse(manifestBytes), record);
  for (const [name, expected] of Object.entries(manifest.files)) {
    assert.equal(
      digest(await readFile(path.join(versionRoot, name))),
      expected,
      `local snapshot payload differs: ${name}`,
    );
  }
  return { root, record, indexBytes, manifestBytes, manifest };
}

export async function probeDeployment(config, fetcher = fetch) {
  const origin = originUrl(config.origin);
  const redirects = (config.redirectOrigins ?? []).map((value) =>
    originUrl(value, false),
  );
  const artifact = await checkedArtifact(config);
  const accessHeaders = {};
  if (config.expectAccess) {
    assert.ok(
      config.accessClientId && config.accessClientSecret,
      "protected deployment probe needs Access service-token secrets",
    );
    accessHeaders["CF-Access-Client-Id"] = config.accessClientId;
    accessHeaders["CF-Access-Client-Secret"] = config.accessClientSecret;
  }
  const deadline = AbortSignal.timeout(180_000);
  async function request(url, { anonymous = false, statuses = [200] } = {}) {
    const response = await fetcher(url, {
      redirect: anonymous ? "manual" : "error",
      headers: anonymous ? {} : accessHeaders,
      signal: AbortSignal.any([deadline, AbortSignal.timeout(30_000)]),
    });
    assert.ok(
      statuses.includes(response.status),
      `${url.pathname}: HTTP ${response.status}`,
    );
    return response;
  }
  async function bytes(route) {
    const response = await request(new URL(route, origin));
    return { response, bytes: Buffer.from(await response.arrayBuffer()) };
  }
  async function current(route, name) {
    const result = await bytes(route);
    assert.ok(
      result.bytes.equals(await readFile(path.join(artifact.root, name))),
      `deployed current asset differs from local artifact: ${route}`,
    );
    return result;
  }

  if (config.expectAccess) {
    const blocked = await request(origin, {
      anonymous: true,
      statuses: [302, 401, 403],
    });
    if (blocked.status === 302) {
      const location = blocked.headers.get("location");
      assert.ok(location, "Access challenge is missing its location");
      const login = new URL(location, origin);
      assert.ok(
        login.protocol === "https:" &&
          /^\/cdn-cgi\/access\/login(?:\/|$)/.test(login.pathname),
        "anonymous redirect is not an Access login challenge",
      );
    }
    await blocked.arrayBuffer();
  }

  const home = (await current("/", "index.html")).bytes.toString("utf8");
  const robots = (await current("/robots.txt", "robots.txt")).bytes.toString(
    "utf8",
  );
  const llms = (await current("/llms.txt", "llms.txt")).bytes.toString("utf8");
  const full = (
    await current("/llms-full.txt", "llms-full.txt")
  ).bytes.toString("utf8");
  const markdown = await current("/guides/agents.md", "guides/agents.md");
  assert.match(
    markdown.response.headers.get("content-type") ?? "",
    /^text\/markdown\b/i,
  );
  assert.match(llms, /\/guides\/agents\.md/);
  assert.doesNotMatch(full, /<WizzyExample\b/);
  if (config.published) {
    assert.doesNotMatch(home, /noindex/i);
    assert.match(robots, /^Allow: \/\s*$/m);
    assert.doesNotMatch(robots, /^Disallow: \/\s*$/m);
    await current("/sitemap-index.xml", "sitemap-index.xml");
  } else {
    assert.match(home, /noindex, nofollow/i);
    assert.match(robots, /^Disallow: \/\s*$/m);
  }

  const index = await bytes("/versions/index.json");
  validateSnapshotIndex(JSON.parse(index.bytes));
  assert.ok(
    index.bytes.equals(artifact.indexBytes),
    "deployed snapshot index differs from local artifact",
  );
  const manifest = await bytes(artifact.record.manifest);
  validateSnapshotManifest(JSON.parse(manifest.bytes), artifact.record);
  assert.ok(
    manifest.bytes.equals(artifact.manifestBytes),
    "deployed snapshot manifest differs from local artifact",
  );
  for (const [name, expected] of Object.entries(artifact.manifest.files)) {
    const payload = await bytes(`/versions/${artifact.record.version}/${name}`);
    assert.equal(
      digest(payload.bytes),
      expected,
      `deployed snapshot payload differs: ${name}`,
    );
  }

  const route = "/guides/agents/?probe=wizzy";
  for (const source of redirects) {
    const response = await request(new URL(route, source), {
      anonymous: true,
      statuses: [301, 308],
    });
    assert.equal(
      new URL(response.headers.get("location"), source).href,
      `https://wizzylang.org${route}`,
      "canonical redirect must preserve the path and query",
    );
    await response.arrayBuffer();
  }
  return { origin: origin.origin, ...artifact.record };
}

if (
  process.argv[1] &&
  import.meta.url === pathToFileURL(path.resolve(process.argv[1])).href
) {
  const { values } = parseArgs({
    options: {
      origin: { type: "string" },
      "artifact-root": { type: "string" },
      version: { type: "string" },
      "source-commit": { type: "string" },
      "language-level": { type: "string" },
      public: { type: "boolean", default: false },
      "expect-access": { type: "boolean", default: false },
      "redirect-origin": { type: "string", multiple: true },
    },
  });
  const result = await probeDeployment({
    origin: values.origin,
    artifactRoot: values["artifact-root"],
    version: values.version,
    sourceCommit: values["source-commit"],
    languageLevel: values["language-level"],
    published: values.public,
    expectAccess: values["expect-access"],
    redirectOrigins: values["redirect-origin"],
    accessClientId: process.env.CF_ACCESS_CLIENT_ID,
    accessClientSecret: process.env.CF_ACCESS_CLIENT_SECRET,
  });
  process.stdout.write(
    `deployment probe matched the supplied artifact for ${result.origin}: ${result.version} at ${result.sourceCommit}\n`,
  );
}
