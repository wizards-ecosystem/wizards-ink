import { getCollection } from "astro:content";
import {
  documentationIdentity,
  siteDescription,
  siteName,
} from "../../scripts/site-metadata.mjs";
import {
  agentDocSections,
  curatedAgentDocs,
  firstSegment,
  markdownPath,
  oneLine,
} from "../lib/agent-docs";
import { sitePath } from "../lib/urls";

export const prerender = true;

const startHere = "learn/writing-wizzy";

export async function buildLlmsIndex(
  origin: URL | undefined,
  version?: string,
) {
  const absolute = (id: string) => {
    const prefix = version ? `versions/${version}/` : "";
    const route = sitePath(`${prefix}${markdownPath(id)}`);
    return origin ? new URL(route, origin).href : route;
  };
  const pages = curatedAgentDocs(
    (await getCollection("docs")).map((entry) => ({
      id: entry.id,
      title: entry.data.title,
      description: oneLine(entry.data.description ?? ""),
    })),
  );
  const identity = documentationIdentity();
  const releaseScope = identity.released
    ? [
        `This documentation was built from Wizzy toolchain ${identity.version}, language`,
        `level ${identity.languageLevel}, at source commit ${identity.sourceCommit}.`,
      ]
    : [
        "Wizzy is experimental and source-only in this build. Programs run,",
        "but this build does not advertise released artifacts or a package ecosystem.",
      ];
  const lines = [
    `# ${siteName}`,
    "",
    `> ${siteDescription}`,
    "",
    ...releaseScope,
    "Treat every page as scoped to what the repository can currently demonstrate:",
    "the status page states what is built, the roadmap states what is planned, and",
    "the accepted decisions and specification are language law over both.",
    "",
  ];
  const start = pages.find((page) => page.id === startHere);
  if (!start) throw new Error(`llms.txt needs its first page: ${startHere}`);
  lines.push(
    "## Start here",
    "",
    `- [${start.title}](${absolute(start.id)}): ${start.description}`,
    "",
  );

  for (const section of agentDocSections) {
    const members = pages.filter(
      (page) =>
        page.id !== startHere && firstSegment(page.id) === section.prefix,
    );
    if (members.length === 0) continue;
    lines.push(`## ${section.title}`, "");
    for (const page of members) {
      const suffix = page.description ? `: ${page.description}` : "";
      lines.push(`- [${page.title}](${absolute(page.id)})${suffix}`);
    }
    lines.push("");
  }
  return `${lines.join("\n").trimEnd()}\n`;
}

export async function GET(context: { site: URL | undefined }) {
  return new Response(await buildLlmsIndex(context.site), {
    headers: { "Content-Type": "text/plain; charset=utf-8" },
  });
}
