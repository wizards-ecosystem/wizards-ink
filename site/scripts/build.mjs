import { spawnSync } from "node:child_process";
import { readFile, stat } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";
import {
  documentationIdentity,
  sitePublic,
  sitePublicDocs,
  socialCard,
  socialImageHeight,
  socialImageWidth,
} from "./site-metadata.mjs";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const astroCli = path.join(root, "node_modules", "astro", "bin", "astro.mjs");
const siteUrl = process.env.SITE_URL;
if (!siteUrl) throw new Error("SITE_URL is required for a production build");
const parsed = new URL(siteUrl);
if (!["http:", "https:"].includes(parsed.protocol))
  throw new Error("SITE_URL must be an HTTP(S) URL");

const pngSignature = Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]);

async function assertSocialCard() {
  const card = socialCard(sitePublic());
  if (card.type !== "image/png") return;
  const file = path.join(root, "public", card.file);
  let bytes;
  try {
    bytes = await readFile(file);
  } catch {
    throw new Error(
      `a published build needs public/${card.file}: rasterize public/social-card.svg to ${socialImageWidth} by ${socialImageHeight}, because major social crawlers do not render SVG previews`,
    );
  }
  if (bytes.length < 24 || !bytes.subarray(0, 8).equals(pngSignature))
    throw new Error(`public/${card.file} is not a PNG`);
  const width = bytes.readUInt32BE(16);
  const height = bytes.readUInt32BE(20);
  if (width !== socialImageWidth || height !== socialImageHeight) {
    throw new Error(
      `public/${card.file} is ${width} by ${height}; the declared Open Graph size is ${socialImageWidth} by ${socialImageHeight}`,
    );
  }
}

function run(command, args) {
  const result = spawnSync(command, args, {
    cwd: root,
    env: process.env,
    stdio: "inherit",
    windowsHide: true,
  });
  if (result.error) throw result.error;
  if (result.status !== 0) process.exit(result.status ?? 1);
}

const runNode = (args) => run(process.execPath, args);

documentationIdentity();
await assertSocialCard();
runNode(["scripts/check.mjs"]);
runNode([astroCli, "build"]);
if (sitePublicDocs()) {
  run(process.env.WIZZY_SITE_PYTHON || "python3", [
    "-B",
    "scripts/package-website-skill.py",
    "--output",
    "dist/skills/wizzy-language.zip",
  ]);
}
const pagefindNoticeVersion = "1.6.0";
const output = path.join(root, "dist");
const pagefind = JSON.parse(
  await readFile(path.join(output, "pagefind", "pagefind-entry.json"), "utf8"),
);
if (pagefind.version !== pagefindNoticeVersion) {
  throw new Error(
    `Pagefind ${pagefind.version} needs refreshed browser asset notices in public/pagefind-licenses.txt`,
  );
}
if (!(await stat(path.join(output, "pagefind-licenses.txt"))).size) {
  throw new Error("The Pagefind browser asset notices are empty");
}
runNode(["scripts/finalize-machine-docs.mjs"]);
runNode(["scripts/check-machine-docs.mjs"]);
runNode(["scripts/check-indexing.mjs"]);
