import { sitePublicDocs } from "../../../scripts/site-metadata.mjs";
import { exampleSources } from "../../generated/examples.mjs";

export const prerender = true;

export function getStaticPaths() {
  return sitePublicDocs()
    ? [
        {
          params: { example: "concurrency" },
          props: { source: exampleSources.concurrency },
        },
      ]
    : [];
}

export function GET({ props }: { props: { source: string } }) {
  return new Response(props.source, {
    headers: { "Content-Type": "text/plain; charset=utf-8" },
  });
}
