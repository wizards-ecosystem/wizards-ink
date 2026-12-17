import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFile, readdir } from "node:fs/promises";
import path from "node:path";
import { pathToFileURL } from "node:url";
import { parseArgs } from "node:util";
import { sitePreviewDocs } from "./site-metadata.mjs";

const hash = (bytes) => createHash("sha256").update(bytes).digest("hex");
const markdown = sitePreviewDocs.map(({ id }) => `${id}.md`);
const routes = {
  "/": "index.html",
  ...Object.fromEntries(
    sitePreviewDocs.map(({ id }) => [`/${id}/`, `${id}/index.html`]),
  ),
  ...Object.fromEntries(markdown.map((file) => [`/${file}`, file])),
  "/llms.txt": "llms.txt",
  "/llms-small.txt": "llms-small.txt",
  "/llms-full.txt": "llms-full.txt",
  "/robots.txt": "robots.txt",
  "/sitemap-index.xml": "sitemap-index.xml",
  "/sitemap-0.xml": "sitemap-0.xml",
  "/social-card.png": "social-card.png",
};

async function readArtifact({ artifactRoot, manifestPath, manifestHash }) {
  assert.ok(
    artifactRoot && manifestPath && /^[0-9a-f]{64}$/.test(manifestHash),
    "the site-only artifact root, manifest, and its SHA-256 are required",
  );
  const entries = await readdir(artifactRoot, {
    recursive: true,
    withFileTypes: true,
  });
  const actual = entries
    .flatMap((entry) => {
      if (entry.isDirectory()) return [];
      assert.ok(entry.isFile(), "the artifact may only contain regular files");
      return [
        path
          .relative(artifactRoot, path.join(entry.parentPath, entry.name))
          .split(path.sep)
          .join("/"),
      ];
    })
    .sort();
  const manifest = await readFile(manifestPath);
  assert.equal(hash(manifest), manifestHash, "artifact manifest hash mismatch");
  const expected = new Map();
  for (const line of manifest.toString("utf8").trimEnd().split("\n")) {
    const row = /^([0-9a-f]{64})  ([\w./-]+)$/.exec(line);
    assert.ok(
      row &&
        !row[2]
          .split("/")
          .some((part) => !part || part === "." || part === "..") &&
        !expected.has(row[2]),
      "invalid artifact manifest row",
    );
    expected.set(row[2], row[1]);
  }
  assert.deepEqual(
    actual,
    [...expected.keys()].sort(),
    "artifact inventory does not match its manifest",
  );
  assert.ok(
    !actual.some((file) => file.startsWith("versions/")),
    "site-only artifact contains release snapshots",
  );
  assert.deepEqual(
    actual.filter((file) => file.endsWith(".html")),
    [
      "404.html",
      ...Object.values(routes).filter((file) => file.endsWith(".html")),
    ].sort(),
    "site-only artifact contains an unreviewed HTML route",
  );
  for (const file of Object.values(routes))
    assert.ok(expected.has(file), `missing artifact route: ${file}`);
  for (const [file, expectedHash] of expected) {
    assert.equal(
      hash(await readFile(path.join(artifactRoot, file))),
      expectedHash,
      `artifact checksum differs: ${file}`,
    );
  }
  return expected;
}

export async function probeSitePreview(config, fetcher = fetch) {
  const origin = new URL(config.origin);
  assert.ok(
    origin.protocol === "https:" &&
      origin.pathname === "/" &&
      !origin.search &&
      !origin.hash &&
      !origin.username &&
      !origin.password,
    "use the HTTPS origin only",
  );
  const expected = await readArtifact(config);
  const headers = {};
  if (config.expectAccess) {
    assert.ok(
      config.accessClientId && config.accessClientSecret,
      "the protected probe requires Access service credentials",
    );
    headers["CF-Access-Client-Id"] = config.accessClientId;
    headers["CF-Access-Client-Secret"] = config.accessClientSecret;
    for (const route of Object.keys(routes)) {
      const anonymous = await fetcher(new URL(route, origin), {
        redirect: "manual",
        signal: AbortSignal.timeout(20_000),
      });
      assert.ok(
        [302, 401, 403].includes(anonymous.status),
        `anonymous request did not meet an Access challenge: ${route}`,
      );
      if (anonymous.status === 302) {
        const login = new URL(anonymous.headers.get("location") ?? "", origin);
        assert.ok(
          login.protocol === "https:" &&
            /^\/cdn-cgi\/access\/login(?:\/|$)/.test(login.pathname),
          "anonymous redirect did not lead to Access login",
        );
      }
      await anonymous.arrayBuffer();
    }
  }
  const request = (route) =>
    fetcher(new URL(route, origin), {
      headers,
      redirect: "error",
      signal: AbortSignal.timeout(20_000),
    });
  for (const [route, file] of Object.entries(routes)) {
    const response = await request(route);
    assert.equal(response.status, 200, `${route}: expected HTTP 200`);
    assert.equal(
      hash(Buffer.from(await response.arrayBuffer())),
      expected.get(file),
      `${route}: deployed bytes differ`,
    );
    if (file.endsWith(".md"))
      assert.match(
        response.headers.get("content-type") ?? "",
        /^text\/markdown\b/i,
        route,
      );
    if (file.endsWith(".txt"))
      assert.match(
        response.headers.get("content-type") ?? "",
        /^text\/plain\b/i,
        route,
      );
  }
  for (const route of [
    "/versions/index.json",
    "/project/launch/",
    "/design/",
    "/learn/installation/",
  ]) {
    const response = await request(route);
    assert.equal(response.status, 404, `${route}: expected HTTP 404`);
    await response.arrayBuffer();
  }
  return {
    origin: origin.href,
    files: expected.size,
    checkedRoutes: Object.keys(routes).length,
  };
}

const isMain =
  process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href;
if (isMain) {
  const { values } = parseArgs({
    options: {
      origin: { type: "string" },
      "artifact-root": { type: "string" },
      manifest: { type: "string" },
      "manifest-sha256": { type: "string" },
      "expect-access": { type: "boolean", default: false },
    },
  });
  const result = await probeSitePreview({
    origin: values.origin,
    artifactRoot: values["artifact-root"],
    manifestPath: values.manifest,
    manifestHash: values["manifest-sha256"],
    expectAccess: values["expect-access"],
    ...(values["expect-access"]
      ? {
          accessClientId: process.env.CF_ACCESS_CLIENT_ID,
          accessClientSecret: process.env.CF_ACCESS_CLIENT_SECRET,
        }
      : {}),
  });
  console.log(
    `Site-only probe matched ${result.checkedRoutes} routes at ${result.origin} (${result.files} manifest files).`,
  );
}
