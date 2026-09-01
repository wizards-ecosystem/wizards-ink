import { spawnSync } from "node:child_process";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const astroCli = path.join(root, "node_modules", "astro", "bin", "astro.mjs");
const siteUrl = process.env.SITE_URL;
if (!siteUrl) throw new Error("SITE_URL is required for a production build");
const parsed = new URL(siteUrl);
if (!["http:", "https:"].includes(parsed.protocol))
  throw new Error("SITE_URL must be an HTTP(S) URL");

function runNode(args) {
  const result = spawnSync(process.execPath, args, {
    cwd: root,
    env: process.env,
    stdio: "inherit",
    windowsHide: true,
  });
  if (result.error) throw result.error;
  if (result.status !== 0) process.exit(result.status ?? 1);
}

runNode(["scripts/check.mjs"]);
runNode([astroCli, "build"]);
runNode(["scripts/check-links.mjs"]);
