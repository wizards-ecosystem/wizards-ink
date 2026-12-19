import { getCollection } from "astro:content";
import {
  documentationIdentity,
  siteName,
  sitePublicDocs,
} from "../../scripts/site-metadata.mjs";
import { renderMachineMarkdown } from "../../scripts/machine-docs.mjs";
import { oneLine, referenceId, writerDocs } from "../lib/agent-docs";
import { agentQuickstart } from "../lib/agent-quickstart";
import { sitePath } from "../lib/urls";

export const prerender = true;

export async function buildLlmsFull(version?: string) {
  const entries = await getCollection("docs");
  const byId = new Map(entries.map((entry) => [entry.id, entry]));
  const pages = entries.map((entry) => ({
    id: entry.id,
    title: entry.data.title,
    description: oneLine(entry.data.description ?? ""),
  }));
  const supporting = new Set([
    "downloads",
    "design/tooling",
    "design/authority",
    "design/concurrency",
  ]);
  const selected = [
    ...writerDocs(pages),
    ...(sitePublicDocs()
      ? pages.filter((page) => supporting.has(page.id))
      : []),
  ].sort(
    (left, right) =>
      Number(right.id === referenceId) - Number(left.id === referenceId) ||
      (sitePublicDocs() ? left.id.localeCompare(right.id) : 0),
  );
  const allIds = new Set(entries.map((entry) => entry.id));
  const identity = documentationIdentity();
  const bodies = [];
  for (const page of selected) {
    const entry = byId.get(page.id);
    if (!entry)
      throw new Error(`missing writer documentation entry: ${page.id}`);
    bodies.push(
      await renderMachineMarkdown(entry, allIds, identity, {
        absolute: true,
        version,
      }),
    );
  }
  const opening = sitePublicDocs()
    ? `${agentQuickstart((route) => new URL(sitePath(route), process.env.SITE_URL).href)}\n\n---\n\n`
    : "";
  return `# ${siteName} full machine documentation\n\n${opening}${bodies.join("\n---\n\n")}`;
}

export async function GET() {
  return new Response(await buildLlmsFull(), {
    headers: { "Content-Type": "text/plain; charset=utf-8" },
  });
}
