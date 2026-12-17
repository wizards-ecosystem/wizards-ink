import { readFile } from "node:fs/promises";
import { defineConfig } from "astro/config";
import { satteri } from "@astrojs/markdown-satteri";
import mdx from "@astrojs/mdx";
import sitemap from "@astrojs/sitemap";
import starlight from "@astrojs/starlight";
import canonicalDocsIntegration from "./scripts/docs-integration.mjs";
import { normalizedBase } from "./scripts/route-manifest.mjs";
import tableScroll from "./scripts/table-scroll.mjs";
import {
  siteDescription,
  socialCard,
  socialImageAlt,
  socialImageHeight,
  socialImageWidth,
  sitePrelaunch,
  sitePublicDocs,
  siteWithoutSource,
  sitePreviewDocs,
  sitePublic,
  themeColor,
} from "./scripts/site-metadata.mjs";
import { stageDocs } from "./scripts/stage-docs.mjs";

await stageDocs();
const wziGrammar = JSON.parse(
  await readFile(
    new URL("../editors/vscode/syntaxes/wzi.tmLanguage.json", import.meta.url),
    "utf8",
  ),
);

const base = normalizedBase(process.env.BASE_PATH);
const site = process.env.SITE_URL;
const indexable = sitePublic();
const prelaunch = sitePrelaunch();
const publicDocs = sitePublicDocs();
const withoutSource = siteWithoutSource();
const asset = (name) => `${base === "/" ? "" : base}/${name}`;

const card = socialCard(indexable);
const socialImage = site
  ? new URL(asset(card.file), site).href
  : asset(card.file);

export default defineConfig({
  site,
  base,
  output: "static",
  ...(withoutSource ? {
    cacheDir: publicDocs ? "./node_modules/.astro-public-docs" : "./node_modules/.astro-site-preview",
  } : {}),
  trailingSlash: "always",
  markdown: {
    processor: satteri({
      hastPlugins: [tableScroll],
      features: {
        smartPunctuation: { quotes: true, dashes: false, ellipses: false },
      },
    }),
    shikiConfig: { langs: [wziGrammar] },
  },
  integrations: [
    canonicalDocsIntegration(),
    {
      name: "client-license-inventory",
      hooks: {
        "astro:build:setup": ({ updateConfig }) => {
          updateConfig({
            environments: {
              client: {
                build: { license: { fileName: "client-licenses.md" } },
              },
            },
          });
        },
      },
    },
    sitemap({ filter: () => indexable }),
    starlight({
      title: "Wizzy",
      description: siteDescription,
      favicon: "favicon.svg",
      disable404Route: true,
      credits: false,
      ...(prelaunch
        ? {}
        : {
            editLink: {
              baseUrl:
                "https://github.com/wizards-ecosystem/wizards-ink/edit/main/site/",
            },
          }),
      pagefind: {
        ranking: { pageLength: 0.35, termFrequency: 0.8, termSaturation: 1.2 },
      },
      social: prelaunch
        ? []
        : [
            {
              icon: "github",
              label: "Wizzy on GitHub",
              href: "https://github.com/wizards-ecosystem/wizards-ink",
            },
          ],
      customCss: ["./src/styles/tokens.css", "./src/styles/docs.css"],
      components: {
        SiteTitle: "./src/components/docs/SiteTitle.astro",
        Head: "./src/components/docs/Head.astro",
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
        {
          tag: "meta",
          attrs: {
            name: "theme-color",
            content: themeColor.light,
            media: "(prefers-color-scheme: light)",
          },
        },
        {
          tag: "meta",
          attrs: {
            name: "theme-color",
            content: themeColor.dark,
            media: "(prefers-color-scheme: dark)",
          },
        },
        { tag: "meta", attrs: { property: "og:image", content: socialImage } },
        {
          tag: "meta",
          attrs: { property: "og:image:type", content: card.type },
        },
        {
          tag: "meta",
          attrs: {
            property: "og:image:width",
            content: String(socialImageWidth),
          },
        },
        {
          tag: "meta",
          attrs: {
            property: "og:image:height",
            content: String(socialImageHeight),
          },
        },
        {
          tag: "meta",
          attrs: { property: "og:image:alt", content: socialImageAlt() },
        },
        {
          tag: "meta",
          attrs: { name: "twitter:image:alt", content: socialImageAlt() },
        },
        ...(indexable
          ? []
          : [
              {
                tag: "meta",
                attrs: { name: "robots", content: "noindex, nofollow" },
              },
            ]),
      ],
      sidebar: prelaunch
        ? [
            { label: "Home", link: "/" },
            ...sitePreviewDocs.map(({ id }) => ({ slug: id })),
          ]
        : [
            { label: "Home", link: "/" },
            {
              label: "Learn",
              items: [
                { slug: "learn" },
                { slug: "learn/writing-wizzy" },
                { slug: "learn/installation" },
                ...(publicDocs ? [{ slug: "downloads" }] : []),
                { slug: "learn/first-project" },
              ],
            },
            {
              label: "Compare",
              items: [
                { slug: "compare" },
                { slug: "compare/go" },
                { slug: "compare/rust" },
              ],
            },
            {
              label: "Guides",
              items: [
                { autogenerate: { directory: "guides", collapsed: false } },
              ],
            },
            {
              label: "Reference",
              items: [
                { slug: "reference" },
                { slug: "reference/cli" },
                { slug: "reference/diagnostics" },
                { slug: "reference/standard-library" },
                { slug: "reference/authority" },
                { slug: "reference/spec" },
              ],
            },
            {
              label: "Concepts",
              items: [
                { slug: "concepts" },
                { slug: "concepts/value-semantics" },
                { slug: "concepts/compiler-as-service" },
              ],
            },
            {
              label: "Design",
              collapsed: true,
              items: [
                { slug: "design" },
                { slug: "design/vision" },
                { slug: "design/architecture" },
                { slug: "design/authority" },
                { slug: "design/effects" },
                { slug: "design/resources" },
                { slug: "design/concurrency" },
                { slug: "design/memory" },
                { slug: "design/tooling" },
                { slug: "design/host-semantics" },
                { slug: "design/portable-bytecode" },
                { slug: "design/decisions" },
                { slug: "design/formal" },
              ],
            },
            {
              label: "Project",
              items: [
                { slug: "project/documentation" },
                { slug: "project/status" },
                { slug: "project/roadmap" },
                { slug: "project/contributing" },
                { slug: "project/writing" },
                { slug: "project/license" },
                { slug: "community" },
              ],
            },
          ],
    }),
    mdx({ optimize: true }),
  ],
});
