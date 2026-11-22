import { getCollection } from "astro:content";
import { documentationIdentity } from "../../scripts/site-metadata.mjs";
import { renderMachineMarkdown } from "../../scripts/machine-docs.mjs";
import { referenceId } from "../lib/agent-docs";

export const prerender = true;

export async function buildLlmsSmall(version?: string) {
  const entries = await getCollection("docs");
  const entry = entries.find((candidate) => candidate.id === referenceId);
  if (!entry) throw new Error(`llms-small.txt needs ${referenceId}`);
  return renderMachineMarkdown(
    entry,
    new Set(entries.map((candidate) => candidate.id)),
    documentationIdentity(),
    { absolute: true, version },
  );
}

export async function GET() {
  return new Response(await buildLlmsSmall(), {
    headers: { "Content-Type": "text/plain; charset=utf-8" },
  });
}
