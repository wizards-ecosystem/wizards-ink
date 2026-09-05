export type AgentDoc = {
  id: string;
  title: string;
  description: string;
};

export const agentDocSections = [
  { title: "Learn", prefix: "learn" },
  { title: "Guides", prefix: "guides" },
  { title: "Reference", prefix: "reference" },
  { title: "Concepts", prefix: "concepts" },
  { title: "Project", prefix: "project" },
  { title: "Community", prefix: "community" },
  { title: "Optional", prefix: "design" },
] as const;

const summarizedPrefixes = [
  "design/decisions",
  "design/research",
  "design/formal",
];
const withheldPrefixes = ["project/launch"];

function underPrefix(id: string, prefix: string): boolean {
  return id === prefix || id.startsWith(`${prefix}/`);
}

export function firstSegment(id: string): string {
  return id.split("/")[0] ?? id;
}

export function oneLine(value: string): string {
  return value.replace(/\s+/g, " ").trim();
}

export function curatedAgentDocs(pages: AgentDoc[]): AgentDoc[] {
  return pages
    .filter((page) => !withheldPrefixes.some((p) => underPrefix(page.id, p)))
    .filter(
      (page) =>
        !summarizedPrefixes.some(
          (p) => underPrefix(page.id, p) && page.id !== p,
        ),
    )
    .sort((left, right) => left.id.localeCompare(right.id));
}

export function markdownPath(id: string): string {
  return `${id.replace(/\/index$/, "")}.md`;
}
