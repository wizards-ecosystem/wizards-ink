import { readFile } from "node:fs/promises";
import { defineConfig } from "astro/config";
import { satteri } from "@astrojs/markdown-satteri";
import mdx from "@astrojs/mdx";
import starlight from "@astrojs/starlight";
import canonicalDocsIntegration from "./scripts/docs-integration.mjs";
import { stageDocs } from "./scripts/stage-docs.mjs";

await stageDocs();
const wziGrammar = JSON.parse(
  await readFile(
    new URL("./src/languages/wzi.tmLanguage.json", import.meta.url),
    "utf8",
  ),
);

function normalizedBase(value) {
  if (!value || value === "/") return "/";
  return `/${value.replace(/^\/+|\/+$/g, "")}`;
}

const base = normalizedBase(process.env.BASE_PATH);
const site = process.env.SITE_URL;
const asset = (name) => `${base === "/" ? "" : base}/${name}`;
const socialImage = site
  ? new URL(asset("social-card.svg"), site).href
  : asset("social-card.svg");

export default defineConfig({
  site,
  base,
  output: "static",
  trailingSlash: "always",
  markdown: {
    processor: satteri({
      features: {
        smartPunctuation: { quotes: true, dashes: false, ellipses: false },
      },
    }),
    shikiConfig: { langs: [wziGrammar] },
  },
  integrations: [
    canonicalDocsIntegration(),
    starlight({
      title: "Wizzy",
      description:
        "Readable systems programming with compiler-checked authority.",
      favicon: "favicon.svg",
      disable404Route: true,
      credits: false,
      editLink: {
        baseUrl:
          "https://github.com/wizards-ecosystem/wizards-ink/edit/main/site/",
      },
      pagefind: {
        ranking: { pageLength: 0.35, termFrequency: 0.8, termSaturation: 1.2 },
      },
      social: [
        {
          icon: "github",
          label: "Wizzy on GitHub",
          href: "https://github.com/wizards-ecosystem/wizards-ink",
        },
      ],
      customCss: ["./src/styles/tokens.css", "./src/styles/docs.css"],
      components: {
        SocialIcons: "./src/components/docs/PrimaryNav.astro",
        Footer: "./src/components/docs/Footer.astro",
      },
      expressiveCode: {
        themes: ["github-dark", "github-light"],
        useStarlightDarkModeSwitch: true,
        useStarlightUiThemeColors: true,
        shiki: { langs: [wziGrammar] },
        styleOverrides: { borderRadius: "0.55rem" },
      },
      head: [
        { tag: "meta", attrs: { name: "theme-color", content: "#241345" } },
        { tag: "meta", attrs: { property: "og:site_name", content: "Wizzy" } },
        { tag: "meta", attrs: { property: "og:image", content: socialImage } },
        {
          tag: "meta",
          attrs: { name: "twitter:card", content: "summary_large_image" },
        },
      ],
      sidebar: [
        { label: "Home", link: "/" },
        {
          label: "Learn",
          items: [
            { slug: "learn" },
            { slug: "learn/tour" },
            { slug: "learn/installation" },
            { slug: "learn/first-project" },
            { slug: "learn/examples" },
          ],
        },
        {
          label: "Guides",
          items: [{ autogenerate: { directory: "guides", collapsed: false } }],
        },
        {
          label: "Reference",
          items: [
            { slug: "reference" },
            { slug: "reference/cli" },
            { slug: "reference/diagnostics" },
            { slug: "reference/standard-library" },
            { slug: "reference/effects" },
            { slug: "reference/capabilities" },
            { slug: "reference/tooling" },
            { slug: "reference/spec" },
          ],
        },
        {
          label: "Concepts",
          items: [
            { slug: "concepts" },
            { slug: "concepts/value-semantics" },
            { slug: "concepts/authority" },
            { slug: "concepts/resources" },
            { slug: "concepts/colorless-concurrency" },
            { slug: "concepts/compiler-as-service" },
            { slug: "concepts/memory-model" },
          ],
        },
        {
          label: "Design and research",
          collapsed: true,
          items: [
            { slug: "design" },
            { slug: "design/vision" },
            { slug: "design/architecture" },
            { slug: "design/decisions" },
            { slug: "design/formal" },
            { slug: "design/research" },
          ],
        },
        {
          label: "Project",
          items: [
            { slug: "project/status" },
            { slug: "project/roadmap" },
            { slug: "project/contributing" },
            { slug: "project/license" },
            { slug: "community" },
          ],
        },
      ],
    }),
    mdx({ optimize: true }),
  ],
});
