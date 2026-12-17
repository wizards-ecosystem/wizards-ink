import { getCollection } from "astro:content";
import {
  documentationIdentity,
  siteDescription,
  siteName,
  sitePrelaunch,
  sitePublicDocs,
} from "../../scripts/site-metadata.mjs";
import { workspaceVersion } from "../generated/toolchain.mjs";
import {
  firstSegment,
  markdownPath,
  oneLine,
  optionalIds,
  referenceId,
  writerDocs,
  writerSections,
  type AgentDoc,
} from "../lib/agent-docs";
import { sitePath } from "../lib/urls";
import { skillArchive } from "../lib/agent-quickstart";

export const prerender = true;

export async function buildLlmsIndex(
  origin: URL | undefined,
  version?: string,
) {
  const prefix = version ? `versions/${version}/` : "";
  const absolute = (route: string) => {
    const path = sitePath(`${prefix}${route}`);
    return origin ? new URL(path, origin).href : path;
  };
  const all: AgentDoc[] = (await getCollection("docs")).map((entry) => ({
    id: entry.id,
    title: entry.data.title,
    description: oneLine(entry.data.description ?? ""),
  }));
  const link = (page: AgentDoc) => {
    const suffix = page.description ? `: ${page.description}` : "";
    return `- [${page.title}](${absolute(markdownPath(page.id))})${suffix}`;
  };
  const identity = documentationIdentity();
  const scope = sitePublicDocs()
    ? "Documentation for the Wizzy programming language (Wizzylang) at wizzylang.org."
    : sitePrelaunch()
    ? "Public website preview. The compiler, extension, and agent skill are not available to install."
    : identity.released
      ? `Built from Wizzy toolchain ${identity.version}, language level ${identity.languageLevel}, source commit ${identity.sourceCommit}.`
      : `Built from the repository head, Wizzy ${workspaceVersion}, unreleased and source-only.`;
  const find = (id: string) =>
    all.find((page) => page.id === id || page.id === `${id}/index`);
  const reference = find(referenceId);
  if (!reference)
    throw new Error(`llms.txt needs its first page: ${referenceId}`);
  const lines = [
    `# ${siteName}`,
    "",
    `> ${siteDescription}`,
    "",
    scope,
    "",
    "## Start here",
    "",
    ...(sitePublicDocs() ? [
      `- [Checked Wizzy source: concurrency.wzi](${absolute("examples/concurrency.wzi")}): a complete program that prints [36, 49]. Run it with wzi run --allow io concurrency.wzi if the toolchain is installed.`,
      `- [First project](${absolute("learn/first-project.md")}): create, check, and run a project.`,
    ] : []),
    link(reference),
    `- [The same page as one file](${absolute("llms-small.txt")}): ${sitePrelaunch() ? "the language tour in Markdown" : "the reference alone, sized to read in one go"}`,
    "",
  ];
  if (sitePublicDocs()) {
    lines.push(
      "## Coding agents", "",
      `- [Complete agent bundle](${absolute("llms-full.txt")}): when to use Wizzy, setup, one project, compiler queries, and the reference.`,
      `- [Standalone skill ZIP](${absolute(skillArchive)}) or install from the local toolchain with wzi skill install --claude or --codex.`,
      "",
    );
  }
  const writer = writerDocs(all).filter((page) => page.id !== referenceId);
  for (const section of writerSections) {
    const members = writer.filter(
      (page) => firstSegment(page.id) === section.prefix,
    );
    if (members.length === 0) continue;
    lines.push(`## ${section.title}`, "", ...members.map(link), "");
  }
  lines.push(sitePublicDocs() ? "## Design and project" : "## Optional", "");
  for (const id of optionalIds) {
    const page = find(id);
    if (!page) throw new Error(`llms.txt names a missing page: ${id}`);
    lines.push(link(page));
  }
  return `${lines.join("\n").trimEnd()}\n`;
}

export async function GET(context: { site: URL | undefined }) {
  return new Response(await buildLlmsIndex(context.site), {
    headers: { "Content-Type": "text/plain; charset=utf-8" },
  });
}
