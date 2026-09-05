import { mkdtemp, readFile, rm } from "node:fs/promises";
import os from "node:os";
import path from "node:path";
import { spawnSync } from "node:child_process";
import {
  authorityArtifacts,
  diagnosticExamples,
  runnableExamples,
} from "../examples-manifest.mjs";
import { repoRoot } from "./route-manifest.mjs";

function argument(name) {
  const at = process.argv.indexOf(name);
  return at === -1 ? undefined : process.argv[at + 1];
}

const defaultBinary = path.join(
  repoRoot,
  "target",
  "release",
  process.platform === "win32" ? "wzi.exe" : "wzi",
);
const requestedBinary = argument("--wzi") ?? process.env.WZI_BIN;
const binary = requestedBinary
  ? path.resolve(process.cwd(), requestedBinary)
  : defaultBinary;

function normalize(value) {
  return value
    .replaceAll("\r\n", "\n")
    .replaceAll("\\", "/")
    .replaceAll(repoRoot.replaceAll("\\", "/"), "<repo>")
    .trimEnd();
}

function run(args, expectedStatus = 0, cwd = repoRoot) {
  const result = spawnSync(binary, args, {
    cwd,
    encoding: "utf8",
    windowsHide: true,
  });
  if (result.error) throw result.error;
  if (result.status !== expectedStatus) {
    throw new Error(
      `${path.basename(binary)} ${args.join(" ")} exited ${result.status}, expected ${expectedStatus}\n${result.stdout}${result.stderr}`,
    );
  }
  return { stdout: normalize(result.stdout), stderr: normalize(result.stderr) };
}

async function expected(relative) {
  return normalize(
    await readFile(path.join(repoRoot, "examples", "site", relative), "utf8"),
  );
}

function equal(actual, wanted, label) {
  if (actual !== wanted) {
    throw new Error(
      `${label} drifted\n--- expected ---\n${wanted}\n--- actual ---\n${actual}`,
    );
  }
}

const isolatedCwd = await mkdtemp(
  path.join(os.tmpdir(), "wizzy-site-examples-"),
);
try {
  run(["fmt", "--check", "examples/site"]);
  for (const example of runnableExamples) {
    const relativeSource = `examples/site/${example.name}.wzi`;
    const source = path.join(repoRoot, ...relativeSource.split("/"));
    const executionCwd = example.name === "authority" ? isolatedCwd : repoRoot;
    run(["check", "--deny-warnings", relativeSource]);
    run(["test", source], 0, executionCwd);
    const wanted = await expected(`expected/${example.name}.stdout`);
    const vm = run(["run", source], 0, executionCwd).stdout;
    equal(vm, wanted, `${example.name} VM stdout`);
    if (example.treeWalk) {
      equal(
        run(["run", "--tree-walk", source], 0, executionCwd).stdout,
        vm,
        `${example.name} backend stdout`,
      );
    }
  }

  for (const example of diagnosticExamples) {
    const source = `examples/site/${example.path}`;
    const output = run(["check", "--format", "json", source]).stdout;
    equal(
      output,
      await expected(example.artifact),
      `${example.name} diagnostic`,
    );
  }

  const authoritySource = path.join(
    repoRoot,
    "examples",
    "site",
    "authority.wzi",
  );
  equal(
    run(["capabilities", authoritySource], 0, isolatedCwd).stdout,
    await expected(authorityArtifacts.capabilities),
    "authority capabilities",
  );
  const denied = run(["run", authoritySource, "--allow", "io"], 1, isolatedCwd);
  equal(
    [denied.stdout, denied.stderr].filter(Boolean).join("\n"),
    await expected(authorityArtifacts.denied),
    "authority denial",
  );

  process.stdout.write(
    `verified ${runnableExamples.length} runnable examples and ${diagnosticExamples.length} diagnostic fixture\n`,
  );
} finally {
  await rm(isolatedCwd, { recursive: true, force: true });
}
