import { documentationIdentity } from "../../../../scripts/site-metadata.mjs";
import { buildLlmsFull } from "../../llms-full.txt";

export const prerender = true;

export function getStaticPaths() {
  const identity = documentationIdentity();
  return identity.released ? [{ params: { version: identity.version } }] : [];
}

export async function GET() {
  const identity = documentationIdentity();
  return new Response(await buildLlmsFull(identity.version), {
    headers: { "Content-Type": "text/plain; charset=utf-8" },
  });
}
