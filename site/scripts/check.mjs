import { spawnSync } from "node:child_process";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const astroCli = path.join(root, "node_modules", "astro", "bin", "astro.mjs");

function runNode(args) {
  const result = spawnSync(process.execPath, args, {
    cwd: root,
    stdio: "inherit",
    windowsHide: true,
  });
  if (result.error) throw result.error;
  if (result.status !== 0) process.exit(result.status ?? 1);
}

runNode(["scripts/stage-docs.mjs"]);
runNode([
  "--test",
  "scripts/agent-skill.test.mjs",
  "scripts/machine-docs.test.mjs",
  "scripts/probe-deployment.test.mjs",
  "scripts/stage-docs.test.mjs",
  "scripts/site.test.mjs",
]);
runNode([astroCli, "check", "--minimumFailingSeverity", "warning"]);
