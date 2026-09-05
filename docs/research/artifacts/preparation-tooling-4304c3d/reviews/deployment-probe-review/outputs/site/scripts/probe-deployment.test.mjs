import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { mkdir, mkdtemp, rm, writeFile } from "node:fs/promises";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { probeDeployment } from "./probe-deployment.mjs";

const sourceCommit = "a".repeat(40);
const version = "0.1.0-rc.1+build.007";
const versionRoute = `/versions/${version}`;

function json(value) {
  return Buffer.from(JSON.stringify(value, null, 2) + "\n");
}

async function fixture(published, run) {
  const root = await mkdtemp(path.join(os.tmpdir(), "wizzy-deployment-probe-"));
  try {
    const record = {
      version,
      languageLevel: "0.1",
      sourceCommit,
      manifest: `${versionRoute}/manifest.json`,
    };
    const index = {
      schemaVersion: 1,
      versions: [
        {
          ...record,
          version: "0.0.9",
          manifest: "/versions/0.0.9/manifest.json",
        },
        record,
      ],
    };
    const payloads = {
      "llms.txt": Buffer.from("# Wizzy\n[Agents](/guides/agents.md)\n"),
      "llms-full.txt": Buffer.from("# Complete language reference\n"),
      "guides/agents.md": Buffer.from("# Agents\nUse the compiler queries.\n"),
    };
    const manifest = {
      schemaVersion: 1,
      toolchainVersion: version,
      languageLevel: "0.1",
      sourceCommit,
      files: Object.fromEntries(
        Object.entries(payloads).map(([name, bytes]) => [
          name,
          createHash("sha256").update(bytes).digest("hex"),
        ]),
      ),
    };
    const assets = new Map([
      [
        "/",
        Buffer.from(
          published
            ? "<html>Wizzy</html>"
            : '<meta name="robots" content="noindex, nofollow">Wizzy',
        ),
      ],
      [
        "/robots.txt",
        Buffer.from(
          published
            ? "User-agent: *\nAllow: /\n"
            : "User-agent: *\nDisallow: /\n",
        ),
      ],
      ["/sitemap-index.xml", Buffer.from("<sitemapindex />")],
      ["/versions/index.json", json(index)],
      [record.manifest, json(manifest)],
    ]);
    for (const [name, bytes] of Object.entries(payloads)) {
      assets.set(`/${name}`, bytes);
      assets.set(`${versionRoute}/${name}`, bytes);
    }
    for (const [route, bytes] of assets) {
      const name = route === "/" ? "index.html" : route.slice(1);
      const file = path.join(root, name);
      await mkdir(path.dirname(file), { recursive: true });
      await writeFile(file, bytes);
    }
    await run({
      root,
      record,
      index,
      manifest,
      assets,
      requests: [],
      config: {
        origin: "https://preview.example.test",
        artifactRoot: root,
        version,
        sourceCommit,
        languageLevel: "0.1",
        published,
        expectAccess: !published,
        accessClientId: "test-client",
        accessClientSecret: "test-secret",
      },
    });
  } finally {
    await rm(root, { recursive: true, force: true });
  }
}

function mockFetch(state, override = () => undefined) {
  return (input, init) => {
    const url = new URL(input);
    state.requests.push({ url, init });
    assert.ok(init.signal instanceof AbortSignal);
    const anonymous = init.redirect === "manual";
    assert.equal(init.redirect, anonymous ? "manual" : "error");
    assert.deepEqual(
      init.headers,
      anonymous || !state.config.expectAccess
        ? {}
        : {
            "CF-Access-Client-Id": "test-client",
            "CF-Access-Client-Secret": "test-secret",
          },
    );
    const custom = override(url, init);
    if (custom) return Promise.resolve(custom);
    if (anonymous && url.origin === state.config.origin) {
      return Promise.resolve(
        new Response(null, {
          status: 302,
          headers: {
            location:
              "https://access.example.test/cdn-cgi/access/login/application",
          },
        }),
      );
    }
    if (anonymous) {
      return Promise.resolve(
        new Response(null, {
          status: 308,
          headers: {
            location: `https://wizzylang.org${url.pathname}${url.search}`,
          },
        }),
      );
    }
    const bytes = state.assets.get(url.pathname);
    return Promise.resolve(
      new Response(bytes, {
        status: bytes ? 200 : 404,
        headers: {
          "content-type": url.pathname.endsWith(".md")
            ? "text/markdown; charset=utf-8"
            : "text/plain",
        },
      }),
    );
  };
}

test("protected noindex and public deployments bind the requested release and every snapshot payload", async () => {
  for (const published of [false, true]) {
    await fixture(published, async (state) => {
      const result = await probeDeployment(state.config, mockFetch(state));
      assert.equal(result.sourceCommit, sourceCommit);
      assert.equal(result.version, version);
      for (const name of Object.keys(state.manifest.files)) {
        assert.ok(
          state.requests.some(
            ({ url }) => url.pathname === `${versionRoute}/${name}`,
          ),
        );
      }
      assert.equal(
        state.requests.filter(({ init }) => init.redirect === "manual").length,
        published ? 0 : 1,
      );
    });
  }
});

test("the public artifact also passes through the protected pre-promotion check", async () => {
  await fixture(true, async (state) => {
    state.config.expectAccess = true;
    await probeDeployment(state.config, mockFetch(state));
    assert.equal(state.requests[0].init.redirect, "manual");
  });
});

test("missing release inputs and stale local identity fail before any request in both profiles", async () => {
  for (const published of [false, true]) {
    await fixture(published, async (state) => {
      for (const change of [
        { artifactRoot: undefined },
        { version: undefined },
        { version: "0.2.0" },
        { sourceCommit: "b".repeat(40) },
        { languageLevel: "0.2" },
      ]) {
        await assert.rejects(
          probeDeployment({ ...state.config, ...change }, mockFetch(state)),
        );
      }
      assert.equal(state.requests.length, 0);
    });
  }
});

test("a changed local snapshot payload is refused before any request", async () => {
  await fixture(true, async (state) => {
    await writeFile(
      path.join(state.root, "versions", version, "guides", "agents.md"),
      "changed local text",
    );
    await assert.rejects(
      probeDeployment(state.config, mockFetch(state)),
      /local snapshot payload differs/,
    );
    assert.equal(state.requests.length, 0);
  });
});

test("both profiles reject stale source, wrong version, and wrong language in the deployed manifest", async () => {
  for (const published of [false, true]) {
    await fixture(published, async (state) => {
      for (const [change, error] of [
        [{ sourceCommit: "b".repeat(40) }, /source commit mismatch/],
        [{ toolchainVersion: "0.2.0" }, /version mismatch/],
        [{ languageLevel: "0.2" }, /language level mismatch/],
      ]) {
        state.assets.set(
          state.record.manifest,
          json({ ...state.manifest, ...change }),
        );
        await assert.rejects(
          probeDeployment(state.config, mockFetch(state)),
          error,
        );
      }
    });
  }
});

test("both profiles reject an incomplete index, including a missing historical entry", async () => {
  for (const published of [false, true]) {
    await fixture(published, async (state) => {
      for (const versions of [[], [state.record]]) {
        state.assets.set(
          "/versions/index.json",
          json({ ...state.index, versions }),
        );
        await assert.rejects(
          probeDeployment(state.config, mockFetch(state)),
          /snapshot index differs/,
        );
      }
      state.assets.set("/versions/index.json", Buffer.from("{}"));
      await assert.rejects(
        probeDeployment(state.config, mockFetch(state)),
        /invalid snapshot index/,
      );
    });
  }
});

test("both profiles reject changed payloads and a self-consistent replacement manifest", async () => {
  for (const published of [false, true]) {
    await fixture(published, async (state) => {
      const name = "guides/agents.md";
      const changed = Buffer.from("# Other language revision\n");
      state.assets.set(`${versionRoute}/${name}`, changed);
      await assert.rejects(
        probeDeployment(state.config, mockFetch(state)),
        /deployed snapshot payload differs/,
      );
      state.assets.set(
        state.record.manifest,
        json({
          ...state.manifest,
          files: {
            ...state.manifest.files,
            [name]: createHash("sha256").update(changed).digest("hex"),
          },
        }),
      );
      await assert.rejects(
        probeDeployment(state.config, mockFetch(state)),
        /snapshot manifest differs/,
      );
    });
  }
});

test("missing deployed snapshot files do not pass as available routes", async () => {
  await fixture(false, async (state) => {
    state.assets.delete(`${versionRoute}/llms-full.txt`);
    await assert.rejects(
      probeDeployment(state.config, mockFetch(state)),
      /HTTP 404/,
    );
  });
});

test("current assets must match the artifact and its requested indexing profile", async () => {
  for (const published of [false, true]) {
    await fixture(published, async (state) => {
      state.assets.set("/", Buffer.from("<html>Different homepage</html>"));
      await assert.rejects(
        probeDeployment(state.config, mockFetch(state)),
        /current asset differs/,
      );
    });
    await fixture(published, async (state) => {
      await assert.rejects(
        probeDeployment(
          { ...state.config, published: !published },
          mockFetch(state),
        ),
        /noindex/,
      );
    });
  }
});

test("Access requires secrets, anonymous denial, and successful credentialed content", async () => {
  await fixture(false, async (state) => {
    await assert.rejects(
      probeDeployment(
        { ...state.config, accessClientSecret: "" },
        mockFetch(state),
      ),
      /service-token secrets/,
    );
    assert.equal(state.requests.length, 0);
    await assert.rejects(
      probeDeployment(
        state.config,
        mockFetch(state, (_url, init) =>
          init.redirect === "manual"
            ? new Response("anonymous content")
            : undefined,
        ),
      ),
      /HTTP 200/,
    );
    await assert.rejects(
      probeDeployment(
        state.config,
        mockFetch(state, (_url, init) =>
          init.redirect === "manual"
            ? new Response(null, {
                status: 302,
                headers: { location: "https://preview.example.test/elsewhere" },
              })
            : undefined,
        ),
      ),
      /not an Access login challenge/,
    );
    await assert.rejects(
      probeDeployment(
        state.config,
        mockFetch(state, (_url, init) =>
          init.redirect === "error"
            ? new Response("Access denied", { status: 403 })
            : undefined,
        ),
      ),
      /HTTP 403/,
    );
    for (const status of [401, 403]) {
      await probeDeployment(
        state.config,
        mockFetch(state, (_url, init) =>
          init.redirect === "manual"
            ? new Response(null, { status })
            : undefined,
        ),
      );
    }
  });
});

test("credentialed content requests reject redirects and propagate request failures", async () => {
  await fixture(false, async (state) => {
    const redirect = mockFetch(state, (_url, init) =>
      init.redirect === "error"
        ? new Response(null, {
            status: 302,
            headers: { location: "https://other.example.test/" },
          })
        : undefined,
    );
    await assert.rejects(probeDeployment(state.config, redirect), /HTTP 302/);
    await assert.rejects(
      probeDeployment(state.config, (_url, init) => {
        assert.ok(init.signal instanceof AbortSignal);
        return Promise.reject(
          new DOMException("Request aborted", "TimeoutError"),
        );
      }),
      { name: "TimeoutError" },
    );
  });
});

test("HTTP and HTTPS canonical redirects preserve the query and receive no credentials", async () => {
  await fixture(true, async (state) => {
    const config = {
      ...state.config,
      expectAccess: true,
      redirectOrigins: [
        "http://www.wizzylang.org",
        "https://www.wizzylang.org",
      ],
    };
    state.config.expectAccess = true;
    await probeDeployment(config, mockFetch(state));
    const redirects = state.requests.filter(
      ({ url }) => url.hostname === "www.wizzylang.org",
    );
    assert.equal(redirects.length, 2);
    assert.ok(
      redirects.every(
        ({ url, init }) =>
          url.search === "?probe=wizzy" &&
          Object.keys(init.headers).length === 0,
      ),
    );
    await assert.rejects(
      probeDeployment(
        config,
        mockFetch(state, (url) =>
          url.hostname === "www.wizzylang.org"
            ? new Response(null, {
                status: 301,
                headers: { location: "https://wizzylang.org/guides/agents/" },
              })
            : undefined,
        ),
      ),
      /preserve the path and query/,
    );
  });
});
