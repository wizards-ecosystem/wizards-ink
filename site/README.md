# Wizzy website

This directory builds the static homepage and Starlight documentation into `site/dist/`,
including Pagefind search, the sitemap, and machine-readable exports. It has no server,
database, hosted search, analytics, webfont, or runtime dependency on the compiler.

## Local development

Use Node 24.20.0 and pnpm 11.25.0, matching production. The dependency floor is Node
22.20; an older runtime is unsupported even if a check happens to pass. From the
repository root:

```sh
corepack enable
corepack prepare pnpm@11.25.0 --activate
pnpm --dir site install --frozen-lockfile
pnpm --dir site dev
```

The server prints its local URL. Search becomes available in the built site, after
Pagefind indexes the HTML. Canonical Markdown and examples are staged before Astro
loads content; the dev server watches mapped documentation and site examples.

Astro 7.4.12, Starlight 0.43.1, and the other dependencies are pinned in
[package.json](package.json) and the lockfile. TypeScript stays at 6.0.3 because
`@astrojs/check` 0.9.12 does not support TypeScript 7. Upgrade the runtime, package
manager, dependencies, and lockfile together through the full site gate.

## Verify a change

Read [the writing guide](../docs/writing.md) before editing prose. From the repository
root, run:

```sh
cargo test --locked
pnpm --dir site format:check
pnpm --dir site check
cargo build --release --locked -p wzi
pnpm --dir site examples:verify -- --wzi ../target/release/wzi
node scripts/generate_agent_reference.mjs --check
```

On Windows, pass `../target/release/wzi.exe` to the example verifier. It checks
formatting, diagnostics, test results, stdout,
and stored authority and typed-hole output. Finish with the unpublished build below.
No build checks links; at a release, run `pnpm --dir site links:internal` by hand after a
build and fix what it reports.

## Production build

From the repository root:

```sh
SITE_URL=https://wizzylang.org BASE_PATH=/ SITE_PUBLIC=0 pnpm --dir site build
```

In PowerShell:

```powershell
$env:SITE_URL = 'https://wizzylang.org'
$env:BASE_PATH = '/'
$env:SITE_PUBLIC = '0'
pnpm --dir site build
```

`SITE_URL` is required. `BASE_PATH=/` is the production path. `SITE_PUBLIC=0`, or
leaving it unset, emits `noindex, nofollow`, a crawler-denying `robots.txt`, and an SVG
social card. This controls indexing; it does not restrict access to a deployed site.

A versioned compiler release sets `SITE_PUBLIC=1` and requires all of:

- `public/social-card.png` at exactly 1200 by 630;
- `WIZZY_DOCS_VERSION`, a semantic toolchain version;
- `WIZZY_LANGUAGE_LEVEL`, the released language level;
- `WIZZY_SOURCE_COMMIT`, the full 40-character source commit.

The build stages documents, runs Node tests and Astro checks with warnings treated as
failures, emits static files, and builds search and machine documentation.

After dependency installation, builds use local dependencies without network access.
The skill-installation test runs the locked `skills` CLI on this checkout with
`DO_NOT_TRACK=1`, disabling telemetry and audit requests. Probe third-party links
separately with `pnpm --dir site links:external`; network failures are warnings.
Preview `site/dist/` with `pnpm --dir site preview`.

## Website-only preview candidate

For an isolated, indexable website preview before a toolchain release, build with
`SITE_PUBLIC=preview` and no `WIZZY_DOCS_VERSION` or `WIZZY_LANGUAGE_LEVEL`.
This mode includes only the homepage, the language tour, preview status, and their
machine exports. It ships no toolchain, private source links, or version snapshots.
This local build does not authorize a public deployment or replace the release process. See the
[website-only operations checklist](SITE-PREVIEW.md) for protected review and promotion.

## Canonical documentation

[route-manifest.mjs](scripts/route-manifest.mjs) maps public repository documents to
site routes and records exclusions.
[stage-docs.mjs](scripts/stage-docs.mjs) parses Markdown links, maps documents to their
routes, sends other repository files to GitHub, copies local assets, and sets edit URLs
to the original source.

| Content                                     | Edit                                                                                                                              |
| ------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------- |
| Canonical language and project facts        | The owner named in the [documentation map](../docs/README.md)                                                                     |
| Authored lessons, guides, and navigation    | `src/content/docs/`, outside `canonical/`                                                                                         |
| Staged pages, generated data, copied assets | Never edit `src/content/docs/canonical/`, `src/generated/`, or `public/canonical-assets/`; all are regenerated and ignored by Git |

`/project/status/` is staged from `STATUS.md`, and `/learn/writing-wizzy/` from
`docs/wizzy.md` with its included corpus files expanded. The authored CLI reference is read
against `wzi --help` at each release.

## Machine-readable documentation

Every public documentation page has a same-route `.md` twin linked from its HTML.
`llms.txt` leads with Writing Wizzy and indexes the writer's pages (Learn, Guides,
Reference, Concepts), with design and project pages under Optional. `llms-small.txt` is
Writing Wizzy alone, and `llms-full.txt` concatenates the writer's pages, the reference
first. MDX exports expand `WizzyExample` into its checked `.wzi` source.

Promoted builds also emit immutable `/versions/<toolchain-semver>/` documentation with
SHA-256 manifests naming the toolchain version, language level, and source commit.
The build rejects unresolved components, route drift, missing twins or alternates,
stale generated skill references, malformed snapshots, and hash mismatches. The release
workflow verifies and retains previous snapshots and refuses changed bytes at an
existing version.

## Cloudflare Workers Static Assets

Workers Builds publishes the site from the repository's `main` branch. Set its
root to `site/` and build with `SITE_PUBLIC=docs`,
`SITE_URL=https://wizzylang.org`, and `BASE_PATH=/`, without release identity
variables. Run `corepack pnpm install --frozen-lockfile`, `corepack pnpm build`,
and `corepack pnpm links:internal`. The standalone skill generator requires
Python 3.13 or newer; set `WIZZY_SITE_PYTHON` if `python3` points to an older version.

This build publishes the full documentation catalog and the website skill,
without claiming a compiler release or minting a version snapshot. Keep Worker
version URLs behind Cloudflare Access. For a private noindex build use
`SITE_PUBLIC=0`; the separately approved signed release still uses
`SITE_PUBLIC=1` and the [release runbook](../docs/launch/site-operations.md).

## Publication timing and remaining manual work

Keep the versioned release site unpublished until
[Gate 2](../docs/launch/readiness.md#gate-2-public-preview), after the Foundation and
Bootstrap Baseline and the self-hosting fixed point. The
[launch procedure](../docs/launch/site-operations.md#finish-the-launch) records the
manual steps and approvals. Repository CI cannot perform the external account setup.

Add package, playground, news, binary-install, and release-download pages only when the
underlying systems and public artifacts exist. Enable Discussions only after deciding
its moderation and ownership; the current community page routes people to the contribution
process and the support path.
