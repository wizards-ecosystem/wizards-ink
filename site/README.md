# Wizzy website

This directory builds the static Wizzy homepage and Starlight documentation site. The
site has no server, database, hosted search, analytics, or runtime dependency on the
compiler. Pagefind, the sitemap, `llms.txt`, and every page are produced in
`site/dist/`.

The production stack is pinned to Astro 7.2.10, Starlight 0.41.10, Node 24.20.0 LTS,
and pnpm 11.25.0. The locked build and test dependencies require Node 22.20 or newer;
Node 24 is the production LTS selected here. A machine below that floor is unsupported
even when the checks happen to pass on it. pnpm 11.25.0 is the Node 24/Corepack-compatible package-manager version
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

`SITE_URL` is mandatory for the package build script. Production uses the fixed origin
and root path:

```sh
SITE_URL=https://wizzylang.org BASE_PATH=/ pnpm --dir site build
```

For PowerShell:

```powershell
$env:SITE_URL = 'https://wizzylang.org'
$env:BASE_PATH = '/'
pnpm --dir site build
```

`SITE_PUBLIC` marks a build as published. Leave it unset and every page carries
`noindex, nofollow`, `robots.txt` disallows every crawler, and the Open Graph card stays
the SVG. That is what keeps a preview or staging deploy from being indexed before the
launch gate permits it. Set `SITE_PUBLIC=1` and the build instead requires
`public/social-card.png` at exactly 1200 by 630, a semantic toolchain version, released
language level, and full source commit. It refuses any page still carrying a robots
directive and checks that `robots.txt` advertises the sitemap under the real origin.

```sh
SITE_PUBLIC=1 \
SITE_URL=https://wizzylang.org \
BASE_PATH=/ \
WIZZY_DOCS_VERSION=0.1.0 \
WIZZY_LANGUAGE_LEVEL=0.1 \
WIZZY_SOURCE_COMMIT=<40-character-commit> \
pnpm --dir site build
```

The build stages canonical docs, runs Node tests and Astro checks with warnings treated
as failures, emits static files to `site/dist/`, builds the local Pagefind index, sitemap,
and the machine-documentation interfaces, then blocks on broken internal links, anchors,
base-path escapes, missing
metadata, a missing or repeated page-level H1, duplicate element IDs, inaccessible
unnamed links, missing required routes, a sitemap entry outside the published origin and
base, or an indexing state that disagrees with `SITE_PUBLIC`.
Probe external sites separately with `pnpm --dir site links:external`; network failures
are warnings because third-party availability is not a reliable build dependency. After
`pnpm install --frozen-lockfile`, the build uses local dependencies and does not reach the
network. The skill installation test invokes the locked `skills` CLI on this local
repository with `DO_NOT_TRACK=1`, disabling its telemetry and audit requests. The site
also ships no webfont.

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

`/project/status/` is the staged copy of the repository's `STATUS.md`, so it changes only
there and flows through staging like the roadmap and every other canonical page. The tour
and the CLI reference are site-authored; the CLI reference is pinned to `wzi --help` by a
test rather than kept in step by hand.

Prose on every page, authored or staged, follows the writing guide in
[docs/writing.md](../docs/writing.md). After editing a page, run the documentation tests
(`cargo test`), `pnpm --dir site check`, the example verifier, and an unpublished
`pnpm --dir site build`, in that order; the build regenerates the Markdown twins and
checks links, anchors, and metadata.

## Cloudflare Workers Static Assets

Production is the asset-only Worker `wizzylang-site`. It has no Worker script: Cloudflare
serves the checked static files in `site/dist` directly. Do not connect the repository or
enable Cloudflare Workers Builds. GitHub Actions builds, verifies, retains immutable prior
snapshots, uploads an immutable Worker version containing the exact artifact, probes its
protected preview URL, and explicitly promotes that version.

The canonical inventory, launch sequence, rollback, and teardown procedure are in the
[website operations runbook](../docs/launch/site-operations.md). Update its current-state
record whenever an external resource or credential location changes.

The one-time bootstrap must use a `SITE_PUBLIC=0` build. The first Workers upload must be a
deployment, but `workers_dev` is disabled and no custom domain is attached yet, so it has
no public production route:

```sh
SITE_URL=https://wizzylang.org BASE_PATH=/ SITE_PUBLIC=0 pnpm --dir site build
npx wrangler@4.129.0 deploy --config site/wrangler.jsonc
```

After the protected candidate and launch gates pass, attach `wizzylang.org` as a Custom
Domain for this Worker. The domain is a retained Cloudflare setting; the release workflow
changes only versioned static assets and cannot broaden its routes.

In GitHub, create a required-reviewer environment named `production`. Store only:

- `CLOUDFLARE_API_TOKEN`, a custom token with Workers Scripts Edit for only the owning
  account;
- `CLOUDFLARE_ACCOUNT_ID`;
- `CLOUDFLARE_ACCESS_CLIENT_ID` and `CLOUDFLARE_ACCESS_CLIENT_SECRET`, a service token
  allowed through the preview-only Worker Access policy.

Set the non-secret `WIZZY_LANGUAGE_LEVEL` repository variable to the level promoted by
the tag. Once a prior language level exists, set `WIZZY_PREVIOUS_LANGUAGE_LEVEL` too;
packaging then requires its checked-in generated `language-<level>.md` reference. A
manual release-workflow run builds a noindex candidate and, when
`deploy_preview` is selected, uploads it with the alias `preview-<full-source-commit>`.
A public tag always does the same before production promotion. The `production` environment
approval occurs before upload. The workflow then probes the protected hosted route with
the Access service token; production depends on that successful deployment and probe.

Before the first candidate, configure Worker-level Cloudflare Access for previews only on
`wizzylang-site`. Keep the Worker production `workers.dev` route disabled. Configure one
zone-scoped redirect for `www.wizzylang.org` to `https://wizzylang.org`, preserving query
strings and path suffixes. Domain-level redirects cannot be expressed in `_redirects`, so
this is a retained Cloudflare zone setting and the production probe enforces it.

Only a pushed, validated `v*` tag from a public repository can reach the production
deployment job. The [retained Codex/Claude gate](../evals/agents/README.md) validates a
separate evidence commit against the exact candidate source. The complete rebuilt
native/skill archive set must match the retained official candidate checksums before
public attestations, native releases, or crates.io publication. Those releases and the
required environment approval precede production deployment. `main` and pull requests build
`SITE_PUBLIC=0` artifacts and have no deploy job.

The workflow fetches `/versions/index.json` from production, verifies every prior file
against its manifest, carries those snapshots into the candidate, and refuses different
bytes at an existing version. The checked artifact is the rollback unit; Cloudflare also
retains the preceding Worker versions as rollback targets.

## Machine-readable documentation

Every public documentation page has a same-route `.md` twin and an HTML
`rel="alternate"` link. `llms.txt` is the curated index; `llms-full.txt` concatenates that
curation and excludes launch operations. A promoted build also emits immutable
`/versions/<toolchain-semver>/` twins, indexes, and a SHA-256 manifest recording the
toolchain version, language level, and source commit.

Site-authored MDX is expanded before export. `WizzyExample` becomes its checked `.wzi`
source, and the build rejects unresolved components, route drift, a missing twin, a bad
alternate, a stale generated skill reference, a malformed snapshot, or a hash mismatch.

## Publication timing and remaining manual work

Keep the site unpublished until the v0.3 package and authority boundary in
[`ROADMAP.md`](../ROADMAP.md) is held and the referenced
[launch-readiness gates](../docs/launch/readiness.md) permit publication. Learn, Docs,
Concepts, Design, Status, and Community are useful now as an unpublished source-build
site. Packages, a playground, news, install binaries, and release-download pages are
intentionally absent until their underlying systems and public artifacts exist.

Before the first public deployment, a maintainer must:

1. bootstrap the asset-only Worker without a public route, protect its previews, and keep
   Workers Builds disabled;
2. configure the protected GitHub environment, the preview Access policy, the
   `www.wizzylang.org` redirect, and attach the apex Custom Domain only after the candidate
   gate passes;
3. set the released language-level variables, test the exact candidate source C, retain
   its agent rehearsal afterward in E, and pin E as `WIZZY_AGENT_EVIDENCE_COMMIT`; inspect
   the synthetic transcripts and approve their publication with the repository;
4. set the repository homepage after the site is public;
5. rasterize the canonical artwork to a separate 1280 by 640 PNG and set it as the
   GitHub repository social preview;
6. push the reviewed version tag; only that workflow sets `SITE_PUBLIC=1` and turns
   indexing on; and
7. decide whether GitHub Discussions should be enabled before adding any Discussions
   link. The current Community page uses Contributions and Issues only.

These external account changes cannot be made by repository CI. The production workflow
fails closed until their credentials, approval, domain, redirects, Access policy, social
card, release identity, and retained rehearsal are present.
