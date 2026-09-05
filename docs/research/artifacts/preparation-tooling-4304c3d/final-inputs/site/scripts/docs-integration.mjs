import path from "node:path";
import { repoRoot } from "./route-manifest.mjs";
import { stageDocs } from "./stage-docs.mjs";

export function canonicalWatchPaths() {
  return [
    path.join(repoRoot, "docs"),
    path.join(repoRoot, "benchmarks", "memory"),
    path.join(repoRoot, "examples", "site"),
    path.join(repoRoot, "ROADMAP.md"),
    path.join(repoRoot, "CONTRIBUTING.md"),
  ];
}

export default function canonicalDocsIntegration() {
  return {
    name: "wizzy-canonical-docs",
    hooks: {
      "astro:server:setup": ({ logger, server }) => {
        const watched = canonicalWatchPaths();
        server.watcher.add(watched);
        let timer;
        server.watcher.on("all", (_event, changedPath) => {
          if (!watched.some((candidate) => changedPath.startsWith(candidate)))
            return;
          clearTimeout(timer);
          timer = setTimeout(async () => {
            try {
              const routes = await stageDocs();
              logger.info(`restaged ${routes.length} canonical documents`);
            } catch (error) {
              logger.error(
                error instanceof Error ? error.message : String(error),
              );
            }
          }, 80);
        });
      },
    },
  };
}
