import { getCollection } from "astro:content";
import {
  documentationIdentity,
  siteName,
} from "../../scripts/site-metadata.mjs";
import { renderMachineMarkdown } from "../../scripts/machine-docs.mjs";
import { curatedAgentDocs, oneLine } from "../lib/agent-docs";

export const prerender = true;

export async function buildLlmsFull(version?: string) {
  const entries = await getCollection("docs");
  const byId = new Map(entries.map((entry) => [entry.id, entry]));
  const selected = curatedAgentDocs(
    entries.map((entry) => ({
      id: entry.id,
      title: entry.data.title,
      description: oneLine(entry.data.description ?? ""),
    })),
  );
  const allIds = new Set(entries.map((entry) => entry.id));
  const identity = documentationIdentity();
  const bodies = [];
  for (const page of selected) {
    const entry = byId.get(page.id);
    if (!entry)
      throw new Error(`missing curated documentation entry: ${page.id}`);
    bodies.push(
      await renderMachineMarkdown(entry, allIds, identity, {
        absolute: true,
        version,
      }),
    );
  }
  return `# ${siteName} full machine documentation\n\n${bodies.join("\n---\n\n")}`;
}

export async function GET() {
  return new Response(await buildLlmsFull(), {
    headers: { "Content-Type": "text/plain; charset=utf-8" },
  });
}
