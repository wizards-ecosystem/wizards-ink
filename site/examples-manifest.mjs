import { readdir } from "node:fs/promises";
import path from "node:path";
import { repoRoot } from "./scripts/route-manifest.mjs";

const examples = path.join(repoRoot, "examples", "site");

async function stems(directory) {
  return (await readdir(directory))
    .filter((name) => name.endsWith(".wzi"))
    .map((name) => name.slice(0, -".wzi".length))
    .sort();
}

export const runnableExamples = (await stems(examples)).map((name) => ({
  name,
}));

export const diagnosticExamples = (
  await stems(path.join(examples, "diagnostics"))
).map((name) => ({
  name,
  path: `diagnostics/${name}.wzi`,
  artifact: `expected/${name}.json`,
}));

export const authorityArtifacts = {
  denied: "expected/authority.denied.txt",
};
