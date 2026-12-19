import { defineCollection } from "astro:content";
import { glob } from "astro/loaders";
import { z } from "astro/zod";
import { docsLoader } from "@astrojs/starlight/loaders";
import { docsSchema } from "@astrojs/starlight/schema";
import { sitePrelaunch, sitePreviewDocs } from "../scripts/site-metadata.mjs";

const prelaunch = sitePrelaunch();
const scope = prelaunch ? "site-preview" : "full";
const docs = prelaunch
  ? glob({
      base: "./src/content/prelaunch",
      pattern: sitePreviewDocs.map(({ file }) => file),
    })
  : docsLoader();

export const collections = {
  docs: defineCollection({
    loader: {
      name: docs.name,
      async load(context) {
        if (context.meta.get("wizzy-doc-scope") !== scope) {
          context.store.clear();
          context.meta.set("wizzy-doc-scope", scope);
        }
        await docs.load(context);
      },
    },
    schema: docsSchema({
      extend: z.object({ canonicalSource: z.string().optional() }),
    }),
  }),
};
