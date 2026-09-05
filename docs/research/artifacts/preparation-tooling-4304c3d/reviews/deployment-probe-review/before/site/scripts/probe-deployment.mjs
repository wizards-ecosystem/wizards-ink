#!/usr/bin/env node

import assert from "node:assert/strict";

function argument(name, required = true) {
  const index = process.argv.indexOf(name);
  const value = index === -1 ? undefined : process.argv[index + 1];
  if (required && !value) throw new Error(`${name} is required`);
  return value;
}

const origin = new URL(argument("--origin"));
const version = argument("--version", false);
const published = process.argv.includes("--public");
const expectAccess = process.argv.includes("--expect-access");
assert.equal(origin.protocol, "https:", "deployment must use TLS");

const accessHeaders = {};
if (process.env.CF_ACCESS_CLIENT_ID && process.env.CF_ACCESS_CLIENT_SECRET) {
  accessHeaders["CF-Access-Client-Id"] = process.env.CF_ACCESS_CLIENT_ID;
  accessHeaders["CF-Access-Client-Secret"] =
    process.env.CF_ACCESS_CLIENT_SECRET;
}

async function request(route, options = {}) {
  const response = await fetch(new URL(route, origin), {
    redirect: options.redirect ?? "follow",
    headers: options.access === false ? {} : accessHeaders,
  });
  if (options.status)
    assert.ok(
      options.status.includes(response.status),
      `${route}: HTTP ${response.status}`,
    );
  else assert.equal(response.status, 200, `${route}: HTTP ${response.status}`);
  return response;
}

if (expectAccess) {
  const blocked = await request("/", {
    access: false,
    redirect: "manual",
    status: [302, 401, 403],
  });
  assert.ok(
    blocked.status !== 200,
    "preview is reachable without Cloudflare Access",
  );
  assert.ok(
    Object.keys(accessHeaders).length === 2,
    "protected preview smoke test needs Access service-token secrets",
  );
}

const home = await (await request("/")).text();
const robots = await (await request("/robots.txt")).text();
const llms = await (await request("/llms.txt")).text();
const full = await (await request("/llms-full.txt")).text();
const markdown = await request("/guides/agents.md");
assert.match(markdown.headers.get("content-type") ?? "", /^text\/markdown\b/i);
assert.match(llms, /\/guides\/agents\.md/);
assert.doesNotMatch(full, /<WizzyExample\b/);

if (published) {
  assert.doesNotMatch(home, /noindex/i);
  assert.match(robots, /Allow: \//);
  await request("/sitemap-index.xml");
  assert.ok(version, "a public probe needs --version");
  await request(`/versions/${version}/llms.txt`);
  await request(`/versions/${version}/llms-full.txt`);
  await request(`/versions/${version}/manifest.json`);
  await request("/versions/index.json");
} else {
  assert.match(home, /noindex, nofollow/i);
  assert.match(robots, /Disallow: \//);
}

for (let index = 0; index < process.argv.length; index += 1) {
  if (process.argv[index] !== "--redirect-origin") continue;
  const source = new URL(process.argv[index + 1]);
  const response = await fetch(new URL("/guides/agents/", source), {
    redirect: "manual",
  });
  assert.ok(
    [301, 308].includes(response.status),
    `${source.origin}: HTTP ${response.status}`,
  );
  assert.equal(
    new URL(response.headers.get("location"), source).href,
    "https://wizzylang.org/guides/agents/",
  );
}

process.stdout.write(`deployment probe passed for ${origin.origin}\n`);
