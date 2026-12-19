import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { mkdir, mkdtemp, rm, writeFile } from "node:fs/promises";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { probeSitePreview } from "./probe-site-preview.mjs";

const hash = (bytes) => createHash("sha256").update(bytes).digest("hex");

test("site-only probing needs a protected byte match and rejects a live release route", async () => {
  const parent = await mkdtemp(path.join(os.tmpdir(), "wizzy-site-probe-"));
  try {
    const artifactRoot = path.join(parent, "dist");
    const files = [
      "404.html",
      "index.html",
      "learn/writing-wizzy/index.html",
      "project/status/index.html",
      "learn/writing-wizzy.md",
      "project/status.md",
      "llms.txt",
      "llms-small.txt",
      "llms-full.txt",
      "robots.txt",
      "sitemap-index.xml",
      "sitemap-0.xml",
      "social-card.png",
    ];
    for (const file of files) {
      const target = path.join(artifactRoot, file);
      await mkdir(path.dirname(target), { recursive: true });
      await writeFile(target, file);
    }
    const manifestPath = path.join(parent, "SHA256SUMS");
    const manifest = files.map((file) => `${hash(file)}  ${file}\n`).join("");
    await writeFile(manifestPath, manifest);
    const config = {
      origin: "https://preview.example",
      artifactRoot,
      manifestPath,
      manifestHash: hash(manifest),
      expectAccess: true,
      accessClientId: "test id",
      accessClientSecret: "test secret",
    };
    let exposeVersion = false;
    let allowAnonymous = false;
    const request = async (url, options) => {
      if (!options.headers) {
        if (allowAnonymous) return new Response("visible", { status: 200 });
        return new Response(null, {
          status: 302,
          headers: { location: "/cdn-cgi/access/login/app" },
        });
      }
      assert.equal(options.headers["CF-Access-Client-Id"], "test id");
      const route = url.pathname.slice(1);
      const file =
        route === "" || route.endsWith("/") ? `${route}index.html` : route;
      if (!files.includes(file))
        return new Response(null, {
          status: exposeVersion && route === "versions/index.json" ? 200 : 404,
        });
      const contentType = file.endsWith(".md") ? "text/markdown" : "text/plain";
      return new Response(file, { headers: { "content-type": contentType } });
    };
    assert.equal((await probeSitePreview(config, request)).checkedRoutes, 12);
    exposeVersion = true;
    await assert.rejects(
      probeSitePreview(config, request),
      /versions\/index\.json: expected HTTP 404/,
    );
    allowAnonymous = true;
    await assert.rejects(
      probeSitePreview(config, request),
      /anonymous request did not meet an Access challenge/,
    );
    await assert.rejects(
      probeSitePreview({ ...config, manifestHash: "0".repeat(64) }, request),
      /manifest hash mismatch/,
    );
  } finally {
    await rm(parent, { recursive: true, force: true });
  }
});
