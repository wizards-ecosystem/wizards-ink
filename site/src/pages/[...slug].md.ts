import type { CollectionEntry } from "astro:content";
import { getCollection } from "astro:content";
import { renderMachineMarkdown } from "../../scripts/machine-docs.mjs";
import { documentationIdentity } from "../../scripts/site-metadata.mjs";
import { markdownPath } from "../lib/agent-docs";

export const prerender = true;

type Props = {
  entry: CollectionEntry<"docs">;
  allIds: string[];
};

export async function getStaticPaths() {
  const entries = await getCollection("docs");
  const allIds = entries.map((entry) => entry.id);
  const identity = documentationIdentity();
  return entries.flatMap((entry) => {
    const current = {
      params: { slug: markdownPath(entry.id).slice(0, -3) },
      props: { entry, allIds },
    };
    return identity.released
      ? [
          current,
          {
            params: {
              slug: `versions/${identity.version}/${markdownPath(entry.id).slice(0, -3)}`,
            },
            props: { entry, allIds },
          },
        ]
      : [current];
  });
}

export async function GET({ props }: { props: Props }) {
  return new Response(
    await renderMachineMarkdown(
      props.entry,
      new Set(props.allIds),
      documentationIdentity(),
    ),
    { headers: { "Content-Type": "text/markdown; charset=utf-8" } },
  );
}
