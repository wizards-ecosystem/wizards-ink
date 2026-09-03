import { sitePublic } from "../../scripts/site-metadata.mjs";

export const prerender = true;

export function GET({ site }: { site: URL | undefined }) {
  const root = site ?? new URL("http://localhost:4321");
  const base = import.meta.env.BASE_URL;

  // Publication is gated on the launch-readiness record, so a build that has not been
  // marked public refuses crawlers outright. Preview and staging deploys cannot be
  // indexed before the project decides to launch.
  if (!sitePublic()) {
    return text("User-agent: *\nDisallow: /\n");
  }

  const sitemap = new URL(`${base}sitemap-index.xml`, root);
  const llms = new URL(`${base}llms.txt`, root);
  return text(
    `User-agent: *\nAllow: /\nSitemap: ${sitemap}\n\n# Curated index for language models: ${llms}\n`,
  );
}

function text(body: string) {
  return new Response(body, {
    headers: { "Content-Type": "text/plain; charset=utf-8" },
  });
}
