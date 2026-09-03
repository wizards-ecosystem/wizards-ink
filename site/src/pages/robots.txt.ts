import { sitePublic } from "../../scripts/site-metadata.mjs";

export const prerender = true;

function text(body: string) {
  return new Response(body, {
    headers: { "Content-Type": "text/plain; charset=utf-8" },
  });
}

export function GET({ site }: { site: URL | undefined }) {
  // An unpublished build refuses crawlers outright, so a preview deploy cannot be
  // indexed before the launch gate permits it.
  if (!sitePublic()) return text("User-agent: *\nDisallow: /\n");

  const root = site ?? new URL("http://localhost:4321");
  const base = import.meta.env.BASE_URL;
  const sitemap = new URL(`${base}sitemap-index.xml`, root);
  const llms = new URL(`${base}llms.txt`, root);
  return text(
    `User-agent: *\nAllow: /\nSitemap: ${sitemap}\n\n# Curated index for language models: ${llms}\n`,
  );
}
