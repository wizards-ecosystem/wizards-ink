import { getCollection } from "astro:content";
import {
  documentationIdentity,
  siteDescription,
  siteName,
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
  const scope = identity.released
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
    link(reference),
    `- [The same page as one file](${absolute("llms-small.txt")}): the reference alone, sized to read in one go`,
    "",
  ];
  const writer = writerDocs(all).filter((page) => page.id !== referenceId);
  for (const section of writerSections) {
    const members = writer.filter(
      (page) => firstSegment(page.id) === section.prefix,
    );
    if (members.length === 0) continue;
    lines.push(`## ${section.title}`, "", ...members.map(link), "");
  }
  lines.push("## Optional", "");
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
