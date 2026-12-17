import { sitePrelaunch, sitePublicDocs } from "../../scripts/site-metadata.mjs";

export type AgentDoc = {
  id: string;
  title: string;
  description: string;
};

export const referenceId = "learn/writing-wizzy";

export const writerSections = [
  { title: "Learn", prefix: "learn" },
  { title: "Compare", prefix: "compare" },
  { title: "Guides", prefix: "guides" },
  { title: "Reference", prefix: "reference" },
  { title: "Concepts", prefix: "concepts" },
] as const;

export const optionalIds = sitePrelaunch()
  ? ["project/status"]
  : [
      ...(sitePublicDocs() ? ["downloads", "community", "project/license"] : []),
      "design", "design/decisions", "project/status", "project/roadmap",
    ];

export function firstSegment(id: string): string {
  return id.split("/")[0] ?? id;
}

export function oneLine(value: string): string {
  return value.replace(/\s+/g, " ").trim();
}

export function writerDocs(pages: AgentDoc[]): AgentDoc[] {
  return pages
    .filter((page) =>
      writerSections.some(
        (section) => firstSegment(page.id) === section.prefix,
      ),
    )
    .sort((left, right) => left.id.localeCompare(right.id));
}

export function markdownPath(id: string): string {
  return `${id.replace(/\/index$/, "")}.md`;
}
