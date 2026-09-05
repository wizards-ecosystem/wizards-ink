import { documentationIdentity } from "../../../../scripts/site-metadata.mjs";
import { buildLlmsIndex } from "../../llms.txt";

export const prerender = true;

export function getStaticPaths() {
  const identity = documentationIdentity();
  return identity.released ? [{ params: { version: identity.version } }] : [];
}

export async function GET(context: { site: URL | undefined }) {
  const identity = documentationIdentity();
  return new Response(await buildLlmsIndex(context.site, identity.version), {
    headers: { "Content-Type": "text/plain; charset=utf-8" },
  });
}
