import { spawnSync } from "node:child_process";
import { existsSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

export const siteRoot = path.resolve(
  path.dirname(fileURLToPath(import.meta.url)),
  "..",
);
export const repoRoot = path.resolve(siteRoot, "..");

const exactRoutes = [
  ["STATUS.md", "project/status", "Project status"],
  ["ROADMAP.md", "project/roadmap", "Roadmap"],
  ["CONTRIBUTING.md", "project/contributing", "Contributing"],
  ["GOVERNANCE.md", "project/governance", "Governance"],
  ["SECURITY.md", "project/security", "Security reporting"],
  ["SUPPORT.md", "project/support", "Getting help"],
  ["TRADEMARK.md", "project/trademark", "Trademark policy"],
  ["docs/README.md", "project/documentation", "Documentation map"],
  ["docs/contributing/tasks.md", "project/starter-tasks", "Starter tasks"],
  ["docs/wizzy.md", "learn/writing-wizzy", "Language tour"],
  ["docs/evaluate.md", "learn/evaluate", "Evaluate Wizzy"],
  ["docs/writing.md", "project/writing", "Writing documentation"],
  ["docs/vision.md", "design/vision", "Vision"],
  [
    "docs/os-userland.md",
    "design/os-userland",
    "Operating systems and userland",
  ],
  ["docs/design/authority.md", "design/authority", "Authority"],
  [
    "docs/design/compiler-architecture.md",
    "design/architecture",
    "Compiler architecture",
  ],
  ["docs/design/concurrency.md", "design/concurrency", "Colorless concurrency"],
  ["docs/design/effects.md", "design/effects", "Effects"],
  ["docs/design/formal.md", "design/formal", "Formal model"],
  ["docs/design/host-semantics.md", "design/host-semantics", "Host semantics"],
  [
    "docs/design/interactions.md",
    "design/interactions",
    "Interactions and failure domains",
  ],
  ["docs/design/memory.md", "design/memory", "Memory model"],
  [
    "docs/design/portable-bytecode.md",
    "design/portable-bytecode",
    "Portable bytecode",
  ],
  ["docs/design/resources.md", "design/resources", "Resources"],
  ["docs/design/tooling.md", "design/tooling", "Tooling"],
  ["docs/launch/README.md", "project/launch/index", "Launch strategy"],
  ["docs/launch/claims.md", "project/launch/claims", "Public claims matrix"],
  ["docs/launch/positioning.md", "project/launch/positioning", "Positioning"],
  ["docs/launch/press.md", "project/launch/press", "Press and evidence"],
  ["docs/launch/readiness.md", "project/launch/readiness", "Launch readiness"],
  ["benchmarks/README.md", "design/evidence/benchmarks", "Benchmark methods"],
  [
    "evals/agents/RESULTS.md",
    "design/evidence/coding-comparison",
    "Coding comparison",
  ],
  ["benchmarks/memory/README.md", "design/evidence/memory", "Memory evidence"],
  [
    "benchmarks/LINKED_RESULTS.md",
    "design/evidence/linked-results",
    "Linked native results",
  ],
  [
    "benchmarks/memory/RESULTS.md",
    "design/evidence/memory-results",
    "Memory results",
  ],
  [
    "benchmarks/runtime/README.md",
    "design/evidence/runtime",
    "Runtime evidence",
  ],
  [
    "benchmarks/runtime/RESULTS.md",
    "design/evidence/runtime-results",
    "Runtime measurement results",
  ],
  ["benchmarks/scale/README.md", "design/evidence/scale", "Scale evidence"],
  [
    "benchmarks/scale/RESULTS.md",
    "design/evidence/scale-results",
    "Scale measurement results",
  ],
];

const routeGroups = [
  {
    directory: "docs/spec",
    routeDirectory: "reference/spec",
    indexTitle: "Language specification",
    searchable: true,
  },
  {
    directory: "docs/decisions",
    routeDirectory: "design/decisions",
    indexTitle: "Architecture decisions",
    searchable: true,
  },
  {
    directory: "docs/formal",
    routeDirectory: "design/formal",
    indexTitle: "Formal core",
    searchable: true,
  },
  {
    directory: "docs/declarations",
    routeDirectory: "project/declarations",
    searchable: true,
  },
];

const anchorAliases = new Map([
  [
    "docs/formal/core.md",
    [
      {
        alias: "8-stated-properties",
        target: "8-stated-propositions",
      },
    ],
  ],
]);

const excludedExact = new Map([
  ["AGENTS.md", "contributor operating instructions, not reader documentation"],
  [
    ".github/pull_request_template.md",
    "pull-request prompt for reviewers, not reader documentation",
  ],
  ["CLAUDE.md", "tool-specific contributor instructions"],
  ["docs/lanes.md", "contributor work assignment, not reader documentation"],
  [
    "docs/launch/site-operations.md",
    "maintainer launch operations remain reachable in the repository, not site navigation",
  ],
  [
    "ecosystem_todo.md",
    "git-excluded local working note shared across ecosystem checkouts",
  ],
  [
    "README.md",
    "repository landing copy is linked as evidence but is not the site status source",
  ],
  ["generated/README.md", "generated-workspace instructions"],
  ["generated/problems/README.md", "generated benchmark instructions"],
  ["generated/tasks.md", "generated internal task ledger"],
  ["examples/site/README.md", "site fixture maintenance instructions"],
  ["fuzz/README.md", "fuzz-runner contributor instructions"],
  [
    "examples/future/README.md",
    "sketch-directory rules for contributors, not reader documentation",
  ],
]);

const excludedPrefixes = [
  ["crates/", "crate-local package documentation remains on GitHub"],
  [
    "inbox_notes/",
    "git-excluded maintainer prompt inputs are not project documentation",
  ],
  [
    "site/",
    "site implementation and authored pages are loaded directly, not staged as canonical docs",
  ],
];

for (const name of [
  "evals/agents/README.md",
  "evals/backend-artifact-store/README.md",
  "evals/large-file/README.md",
  "evals/package-interop/README.md",
  "evals/leetcode/README.md",
  "evals/predictability/README.md",
  "evals/predictability/answer-key.md",
  "evals/predictability/protocol.md",
  "evals/predictability/reader-sheet.md",
]) {
  excludedExact.set(name, "evaluation instructions stay with their inputs");
}

const basePathSegment = /^[A-Za-z0-9._~-]+$/;

export function normalizedBase(value) {
  if (!value || value === "/") return "/";
  const segments = value.split("/").filter(Boolean);
  if (
    segments.length === 0 ||
    !segments.every((segment) => basePathSegment.test(segment))
  ) {
    throw new Error(
      `BASE_PATH must be a slash-separated URL path such as /wizards-ink, not ${JSON.stringify(value)}. On Git Bash, prefix the command with MSYS_NO_PATHCONV=1.`,
    );
  }
  return `/${segments.join("/")}`;
}

export function toPosix(value) {
  return value.split(path.sep).join("/");
}

// What git tracks or would track, so an ignored copy restored from an evidence tag is never read.
export function repositoryFiles() {
  const listed = spawnSync(
    "git",
    ["ls-files", "-z", "--cached", "--others", "--exclude-standard"],
    { cwd: repoRoot, encoding: "utf8", maxBuffer: 1 << 28 },
  );
  if (listed.status !== 0)
    throw new Error(`git ls-files failed: ${listed.stderr || listed.error}`);
  return listed.stdout
    .split("\0")
    .filter((file) => file && existsSync(path.join(repoRoot, file)))
    .sort((left, right) => left.localeCompare(right));
}

function markdownFiles(directory = "") {
  const prefix = directory ? `${directory}/` : "";
  return repositoryFiles().filter(
    (file) => file.startsWith(prefix) && file.toLowerCase().endsWith(".md"),
  );
}

function groupRoute(group, source) {
  const relative = path.posix.relative(group.directory, source);
  const withoutExtension = relative.slice(0, -3);
  if (withoutExtension.toLowerCase() === "readme") {
    return `${group.routeDirectory}/index`;
  }
  return path.posix.join(group.routeDirectory, withoutExtension);
}

export async function buildRouteManifest() {
  const routes = exactRoutes.map(([source, route, title]) => ({
    source,
    route,
    title,
    anchorAliases: anchorAliases.get(source),
    searchable: !route.startsWith("project/launch/"),
  }));
  for (const group of routeGroups) {
    for (const source of markdownFiles(group.directory)) {
      if (exclusionReason(source)) continue;
      routes.push({
        source,
        route: groupRoute(group, source),
        title: source.endsWith("/README.md") ? group.indexTitle : undefined,
        anchorAliases: anchorAliases.get(source),
        searchable: group.searchable,
      });
    }
  }
  routes.sort((left, right) => left.route.localeCompare(right.route));
  validateRouteManifest(routes);
  return routes;
}

export function validateRouteManifest(routes) {
  const sources = new Set();
  const publicRoutes = new Set();
  for (const entry of routes) {
    if (sources.has(entry.source)) {
      throw new Error(`duplicate canonical source: ${entry.source}`);
    }
    const publicRoute = routeHref(entry.route);
    if (publicRoutes.has(publicRoute)) {
      throw new Error(`duplicate public route: ${publicRoute}`);
    }
    sources.add(entry.source);
    publicRoutes.add(publicRoute);
  }
}

export async function auditedMarkdownFiles() {
  return markdownFiles();
}

export function exclusionReason(source) {
  const exact = excludedExact.get(source);
  if (exact) return exact;
  const prefix = excludedPrefixes.find(([candidate]) =>
    source.startsWith(candidate),
  );
  return prefix?.[1];
}

export async function warnUnmappedMarkdown(routes) {
  const mapped = new Set(routes.map((entry) => entry.source));
  const omissions = [];
  for (const source of await auditedMarkdownFiles()) {
    if (!mapped.has(source) && !exclusionReason(source)) omissions.push(source);
  }
  if (omissions.length > 0) {
    console.warn(
      `unmapped Markdown, not staged:\n${omissions.map((file) => `  ${file}`).join("\n")}`,
    );
  }
}

export function routeHref(route) {
  const normalized = route.endsWith("/index")
    ? route.slice(0, -5)
    : `${route}/`;
  return `/${normalized}`.replace(/\/+/g, "/");
}

export const githubBlobBase =
  "https://github.com/wizards-ecosystem/wizards-ink/blob/main/";
export const githubTreeBase =
  "https://github.com/wizards-ecosystem/wizards-ink/tree/main/";
export const githubEditBase =
  "https://github.com/wizards-ecosystem/wizards-ink/edit/main/";
