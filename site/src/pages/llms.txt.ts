import { getCollection } from "astro:content";
import { siteDescription, siteName } from "../../scripts/site-metadata.mjs";
import { sitePath } from "../lib/urls";

export const prerender = true;

// A curated index, not a dump: the record directories are represented by their own
// index pages so a reader that follows every link still lands on current law rather
// than 118 individual decisions and every dated audit.
const sections: { title: string; prefix: string }[] = [
  { title: "Learn", prefix: "learn" },
  { title: "Guides", prefix: "guides" },
  { title: "Reference", prefix: "reference" },
  { title: "Concepts", prefix: "concepts" },
  { title: "Project", prefix: "project" },
  { title: "Community", prefix: "community" },
  { title: "Optional", prefix: "design" },
];

const summarizedPrefixes = [
  "design/decisions",
  "design/research",
  "design/formal",
];

// Launch operations constrain what maintainers may publish. They are repository
// records, not reader documentation, and the site keeps them out of search too.
const withheldPrefixes = ["project/launch"];

function underPrefix(id: string, prefix: string): boolean {
  return id === prefix || id.startsWith(`${prefix}/`);
}

function firstSegment(id: string): string {
  return id.split("/")[0] ?? id;
}

function oneLine(value: string): string {
  return value.replace(/\s+/g, " ").trim();
}

export async function GET(context: { site: URL | undefined }) {
  const origin = context.site;
  const absolute = (id: string) => {
    const route = sitePath(id === "index" ? "" : `${id}/`);
    return origin ? new URL(route, origin).href : route;
  };

  const pages = (await getCollection("docs"))
    .map((entry) => ({
      id: entry.id,
      title: entry.data.title,
      description: oneLine(entry.data.description ?? ""),
    }))
    .filter((page) => !withheldPrefixes.some((p) => underPrefix(page.id, p)))
    .filter(
      (page) =>
        !summarizedPrefixes.some(
          (p) => underPrefix(page.id, p) && page.id !== p,
        ),
    )
    .sort((left, right) => left.id.localeCompare(right.id));

  const lines = [
    `# ${siteName}`,
    "",
    `> ${siteDescription}`,
    "",
    "Wizzy is an experimental, pre-0.1, source-only language. Programs run, but there",
    "are no released artifacts, no package ecosystem, and no self-hosted compiler.",
    "Treat every page as scoped to what the repository can currently demonstrate:",
    "the status page states what is built, the roadmap states what is planned, and",
    "the accepted decisions and specification are language law over both.",
    "",
  ];

  for (const section of sections) {
    const members = pages.filter(
      (page) => firstSegment(page.id) === section.prefix,
    );
    if (members.length === 0) continue;
    lines.push(`## ${section.title}`, "");
    for (const page of members) {
      const suffix = page.description ? `: ${page.description}` : "";
      lines.push(`- [${page.title}](${absolute(page.id)})${suffix}`);
    }
    lines.push("");
  }

  return new Response(`${lines.join("\n").trimEnd()}\n`, {
    headers: { "Content-Type": "text/plain; charset=utf-8" },
  });
}
