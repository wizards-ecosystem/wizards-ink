import { mkdir, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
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
  return value.replaceAll("\r\n", "\n").trimEnd();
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

// A run sees only the files its opening `// file:` and `// directories:` lines give it, as in the corpus.
async function world(source) {
  const directory = await mkdtemp(
    path.join(os.tmpdir(), "wizzy-site-example-"),
  );
  for (const line of source.split("\n")) {
    if (!line.startsWith("//")) break;
    const comment = line.slice(2).trim();
    if (comment.startsWith("file:")) {
      const entry = comment.slice("file:".length).trim();
      const space = entry.indexOf(" ");
      const file = path.join(directory, ...entry.slice(0, space).split("/"));
      await mkdir(path.dirname(file), { recursive: true });
      await writeFile(file, entry.slice(space + 1));
    } else if (comment.startsWith("directories:")) {
      for (const name of comment.slice("directories:".length).split(","))
        await mkdir(path.join(directory, ...name.trim().split("/")), {
          recursive: true,
        });
    }
  }
  return directory;
}

async function inWorld(relative, args, expectedStatus = 0) {
  const source = path.join(repoRoot, ...relative.split("/"));
  const directory = await world(await readFile(source, "utf8"));
  try {
    return run([...args, source], expectedStatus, directory);
  } finally {
    await rm(directory, { recursive: true, force: true });
  }
}

if (runnableExamples.length === 0 || diagnosticExamples.length === 0)
  throw new Error(
    "examples/site needs a runnable example and a diagnostic one",
  );
run(["fmt", "--check", "examples/site"]);
for (const example of runnableExamples) {
  const source = `examples/site/${example.name}.wzi`;
  run(["check", "--deny-warnings", source]);
  await inWorld(source, ["test"]);
  equal(
    (await inWorld(source, ["run"])).stdout,
    await expected(`expected/${example.name}.stdout`),
    `${example.name} stdout`,
  );
}

for (const example of diagnosticExamples) {
  const output = run([
    "check",
    "--format",
    "json",
    `examples/site/${example.path}`,
  ]).stdout;
  equal(output, await expected(example.artifact), `${example.name} diagnostic`);
}

const denied = await inWorld(
  "examples/site/authority.wzi",
  ["run", "--allow", "io"],
  1,
);
equal(
  [denied.stdout, denied.stderr].filter(Boolean).join("\n"),
  await expected(authorityArtifacts.denied),
  "authority denial",
);

process.stdout.write(
  `verified ${runnableExamples.length} runnable examples and ${diagnosticExamples.length} diagnostic fixture\n`,
);
