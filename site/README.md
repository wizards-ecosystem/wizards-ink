# Wizzy website

This directory builds the static Wizzy homepage and Starlight documentation site. The
site has no server, database, hosted search, analytics, or runtime dependency on the
compiler. Pagefind, the sitemap, and every page are produced in `site/dist/`.

The production stack is pinned to Astro 7.2.10, Starlight 0.41.10, Node 24.20.0 LTS,
and pnpm 11.25.0. Astro 7 requires Node 22.12 or newer; Node 24 is the production LTS
selected here. pnpm 11.25.0 is the Node 24/Corepack-compatible package-manager version
validated with this dependency graph. Upgrade the runtime, package manager, direct
dependencies, and lockfile together through the full site gate. TypeScript is pinned
to 6.0.3 because `@astrojs/check` 0.9.10 does not support TypeScript 7.

## Local development

Install Node 24.20.0, then activate the exact package manager before the first `pnpm`
command. From the repository root:

```sh
corepack enable
corepack prepare pnpm@11.25.0 --activate
pnpm --dir site install --frozen-lockfile
pnpm --dir site dev
```

Or work inside this directory:

```sh
cd site
corepack enable
corepack prepare pnpm@11.25.0 --activate
pnpm install --frozen-lockfile
pnpm dev
```

The development server prints its local URL. Search is intentionally unavailable in
development because Pagefind indexes the finished static HTML. Canonical Markdown and
site examples are staged before Astro discovers content, and the dev server watches all
mapped documentation, `benchmarks/memory/`, and `examples/site/` for changes.

Useful checks from the repository root are:

```sh
pnpm --dir site format:check
pnpm --dir site check
cargo build --release --locked -p wzi
pnpm --dir site examples:verify -- --wzi ../target/release/wzi
```

On Windows, pass `../target/release/wzi.exe` to the last command. The example verifier
format-checks and warning-checks every site program, runs its tests, compares stdout,
compares the VM and tree walker where both are supported, and checks the stored authority
and typed-hole output byte for byte.

## Production build

`SITE_URL` is mandatory for the package build script. Use the public origin without the
GitHub Pages repository path; set that path separately with `BASE_PATH`.

```sh
SITE_URL=https://docs.example.org pnpm --dir site build
```

For PowerShell:

```powershell
$env:SITE_URL = 'https://docs.example.org'
$env:BASE_PATH = ''
pnpm --dir site build
```

The build stages canonical docs, runs Node tests and Astro checks with warnings treated
as failures, emits static files to `site/dist/`, builds the local Pagefind index and
sitemap, then blocks on broken internal links, anchors, base-path escapes, missing
metadata, a missing or repeated page-level H1, duplicate element IDs, inaccessible
unnamed links, or missing required routes.
Probe external sites separately with `pnpm --dir site links:external`; network failures
are warnings because third-party availability is not a reliable build dependency.

Serve the result with any static file server. For example, from `site/`:

```sh
pnpm preview
```

## Canonical documentation

Repository Markdown remains the source of truth. `scripts/route-manifest.mjs` maps each
public document to a reader-facing route and records reviewed exclusions for stale,
historical, crate-local, and maintainer-only files. `scripts/stage-docs.mjs` parses links
through a Markdown AST, rewrites mapped documents to their public routes, sends other
repository files to GitHub, copies local assets safely, adds canonical edit URLs, and
writes disposable content under `src/content/docs/canonical/`.

Do not edit `src/content/docs/canonical/`, `src/generated/`, or
`public/canonical-assets/`; all three are regenerated and git-ignored. Site-authored
Learn, Guide, Reference, Concepts, Project, and Community pages live beside them in
`src/content/docs/`. Canonical pages override Starlight's edit URL to point at the
original repository file. Site-authored pages point at their real file under `site/`.

The repository currently has no canonical `STATUS.md`, tour, or CLI guide. Therefore
`/project/status/` is an explicitly site-owned snapshot that links to `ROADMAP.md`, the
launch-readiness and claims records, and implementation evidence. Update that snapshot
in the same pull request whenever a phase changes; the roadmap and other canonical pages
flow through staging automatically.

## Cloudflare Pages

Cloudflare Pages is the recommended first host once public deployment is authorized. It
needs no adapter or credentials in this repository. Connect the Git repository manually
and use:

- Production branch: `main`
- Root directory: repository root
- Build command:
  `corepack enable && corepack prepare pnpm@11.25.0 --activate && pnpm --dir site install --frozen-lockfile && pnpm --dir site build`
- Build output directory: `site/dist`
- `NODE_VERSION`: `24.20.0`
- `PNPM_VERSION`: `11.25.0`
- `SITE_URL`: the final `https://` origin
- `BASE_PATH`: unset for a root or custom-domain deployment

Cloudflare Git integration supplies branch and pull-request previews after a maintainer
connects it. No `wrangler.toml` is used. When the custom domain changes, update
`SITE_URL` and rebuild so canonical URLs, Open Graph metadata, `robots.txt`, and the
sitemap agree.

## GitHub Pages fallback

The site supports a repository base path. This produces the shape for
`https://wizards-ecosystem.github.io/wizards-ink/`:

```sh
SITE_URL=https://wizards-ecosystem.github.io BASE_PATH=/wizards-ink pnpm --dir site build
```

The checked-in site workflow validates exactly that shape and uploads `site/dist/` as a
build artifact. It deliberately does not deploy. A maintainer must authorize and add the
one chosen Pages publication mechanism if GitHub Pages becomes the host. Do not enable a
second production deploy beside Cloudflare Pages.

Netlify, object storage, and a plain web server can serve the same `site/dist/` directory.
Set `SITE_URL` and `BASE_PATH` to match the public mount before building.

## Publication timing and remaining manual work

Keep the site unpublished until the v0.3 package and authority boundary in
[`ROADMAP.md`](../ROADMAP.md) is held and the referenced
[launch-readiness gates](../docs/launch/readiness.md) permit publication. Learn, Docs,
Concepts, Design, Status, and Community are useful now as an unpublished source-build
site. Packages, a playground, news, install binaries, and release-download pages are
intentionally absent until their underlying systems and public artifacts exist.

Before the first public deployment, a maintainer must:

1. choose Cloudflare Pages or GitHub Pages as the single production deployment;
2. connect the repository and preview builds in that host's UI;
3. choose the public domain and set the exact `SITE_URL` (and `BASE_PATH` if needed);
4. set the repository homepage after the site is public;
5. rasterize `public/social-card.svg` to a 1200 by 630 PNG for the site's Open Graph
   metadata and update both metadata paths, because major social crawlers do not reliably
   accept SVG preview images;
6. rasterize the same canonical artwork to a separate 1280 by 640 PNG and set it as the
   GitHub repository social preview; and
7. decide whether GitHub Discussions should be enabled before adding any Discussions
   link. The current Community page uses Contributions and Issues only.

These are external publication decisions, not build blockers. No credentials or paid
service are required to build and inspect the complete static site locally.
