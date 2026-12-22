import path from "node:path";
import { unified } from "unified";
import remarkParse from "remark-parse";
import remarkGfm from "remark-gfm";
import remarkStringify from "remark-stringify";
import { visit } from "unist-util-visit";
import { exampleSources } from "../src/generated/examples.mjs";
import { releaseStatus, sitePublicDocs } from "./site-metadata.mjs";

const processor = unified()
  .use(remarkParse)
  .use(remarkGfm)
  .use(remarkStringify, { bullet: "-", fences: true, listItemIndent: "one" });

function splitSuffix(url) {
  const at = url.search(/[?#]/);
  return at === -1 ? [url, ""] : [url.slice(0, at), url.slice(at)];
}

function machinePath(id) {
  return `${id.replace(/\/index$/, "")}.md`;
}

function relativeMachineHref(fromId, toId) {
  const from = path.posix.dirname(machinePath(fromId));
  let relative = path.posix.relative(from, machinePath(toId));
  if (!relative.startsWith(".")) relative = `./${relative}`;
  return relative;
}

function expandExamples(body, id) {
  let expanded = body
    .replace(
      /^import\s+(?:WizzyExample|ReleaseStatus)\s+from\s+[^\n]+;?\s*$/gm,
      "",
    )
    .replace(/<ReleaseStatus\s*\/>/g, releaseStatus());
  expanded = expanded.replace(
    /<WizzyExample\s+name="([a-z_]+)"(?:\s+title="[^"]+")?\s*\/>/g,
    (_, name) => {
      const source = exampleSources[name];
      if (typeof source !== "string") {
        throw new Error(
          `unknown WizzyExample in machine documentation: ${name}`,
        );
      }
      const sourcePath =
        name === "typed_hole" ? "diagnostics/typed_hole.wzi" : `${name}.wzi`;
      return [
        "```wzi",
        source.trimEnd(),
        "```",
        ...(sitePublicDocs()
          ? []
          : [
              "",
              `[Compiler-verified source](https://github.com/wizards-ecosystem/wizards-ink/blob/main/examples/site/${sourcePath})`,
            ]),
      ].join("\n");
    },
  );
  if (
    /^import\s+.*\.astro["'];?\s*$/m.test(expanded) ||
    /<WizzyExample\b/.test(expanded)
  ) {
    const unresolved = expanded
      .split("\n")
      .find(
        (line) =>
          /^import\s+.*\.astro["'];?\s*$/.test(line) ||
          /<WizzyExample\b/.test(line),
      );
    throw new Error(
      `${id}: machine documentation contains unresolved MDX: ${unresolved}`,
    );
  }
  return expanded.trim();
}

async function rewriteAuthoredLinks(id, source, allIds, options) {
  const tree = processor.parse(source);
  visit(tree, (node) => {
    if (
      node.type !== "link" &&
      node.type !== "image" &&
      node.type !== "definition"
    )
      return;
    const url = node.url;
    if (!url || url.startsWith("#") || /^[a-z][a-z+.-]*:/i.test(url)) return;
    const [urlPath, suffix] = splitSuffix(url);
    const humanBase = new URL(
      `${id.replace(/\/index$/, "")}/`,
      "https://wizzylang.org/",
    );
    const resolved = new URL(urlPath, humanBase);
    if (resolved.pathname.startsWith("/canonical-assets/")) {
      node.url = options.absolute
        ? `https://wizzylang.org${resolved.pathname}${suffix}`
        : `${resolved.pathname}${suffix}`;
      return;
    }
    const target = decodeURIComponent(resolved.pathname).replace(
      /^\/+|\/+$/g,
      "",
    );
    if (!allIds.has(target)) return;
    const prefix = options.version ? `versions/${options.version}/` : "";
    node.url = options.absolute
      ? `https://wizzylang.org/${prefix}${machinePath(target)}${suffix}`
      : `${relativeMachineHref(id, target)}${suffix}`;
  });
  return `${processor.stringify(tree).trim()}\n`;
}

function header(identity, route) {
  if (identity.sourceCommit === "public-docs")
    return `<!-- wizzy-doc: route=${route} -->\n\n`;
  return (
    `<!-- wizzy-doc: toolchain=${identity.version}; ` +
    `language-level=${identity.languageLevel}; source=${identity.sourceCommit}; ` +
    `route=${route} -->\n\n`
  );
}

export async function renderMachineMarkdown(
  entry,
  allIds,
  identity,
  options = {},
) {
  const source = entry.data.canonicalSource
    ? entry.body
    : expandExamples(entry.body, entry.id);
  const body = await rewriteAuthoredLinks(
    entry.id,
    `# ${entry.data.title}\n\n${source}`,
    allIds,
    options,
  );
  return `${header(identity, entry.id)}${body.trim()}\n`;
}
