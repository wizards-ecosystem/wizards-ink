# Wizzy website operations

Until the first release is promoted, Cloudflare Workers Builds publishes the documentation site
of `wizzylang-site` from `main`, built in `SITE_PUBLIC=docs` mode. The apex `wizzylang.org` was
attached on 2026-12-17 and has served that build since then. From the first release on, those
builds are off, and the site changes only when the release operator promotes the attested archive
of a reviewed release tag.
The [release checklist](readiness.md#gate-2-public-preview) governs public launch.

## Worker configuration

Open **Builds** under **Settings** for **wizzylang-site** in Cloudflare. It builds
`wizards-ecosystem/wizards-ink` on `main` with the repository root `site`.

| Setting | Value |
| --- | --- |
| Build steps | `corepack pnpm install --frozen-lockfile`, `corepack pnpm build`, then `corepack pnpm links:internal` |
| Build variables | `SITE_PUBLIC=docs`, `SITE_URL=https://wizzylang.org`, `BASE_PATH=/` |

The build sets no release identity variables (`WIZZY_DOCS_VERSION`, `WIZZY_LANGUAGE_LEVEL`,
`WIZZY_SOURCE_COMMIT`), and a `docs` build refuses them. It publishes the full documentation
catalog and the website skill without claiming a compiler release or minting a version
snapshot. The [site README](../../site/README.md#cloudflare-workers-static-assets) owns the
build details. A signed release is not built here: the release procedure below uploads the
attested archive built with `SITE_PUBLIC=1`.

Keep the production `workers.dev` route disabled and version URLs behind the existing
Cloudflare Access application. `site/wrangler.jsonc` defines the Worker. For operator
uploads, use a Workers Scripts Write credential. For the authenticated preview probe,
use a service token admitted only by the preview policy. Keep credentials and account
identifiers in the maintainer's private store.

## Finish the launch

The [language owner](../../GOVERNANCE.md#releases-and-publication) owns the release,
preview checks, promotion, rollback and cleanup. There is no backup release owner.
If the owner is unavailable, the release waits.

Use one reviewed candidate source commit C. Retain complete agent evidence privately and
publish its validated summary in a separate commit E whose sole parent is C.
[Rehearsal instructions](../../evals/agents/README.md)

Release rehearsals read the live snapshot index. At the first launch, verify the
current documentation build through its protected version URL before approving public
routes. The apex `wizzylang.org` is already attached as a Worker Custom Domain (2026-12-17).
Until the first promotion, check that the `www` record redirects both schemes to the apex with a
301 or 308 that keeps the path and query, and that the apex serves the documentation site and
returns 404 at `/versions/index.json`. Attaching the apex was the first public exposure. Approve any
further routing change before making it.

### 1. Rehearse the candidate

1. Confirm the repository is public. Dispatch the manual [release workflow](../../.github/workflows/release.yml)
   at C with the intended tag. Download `release-rehearsal-v<version>` and `wizzy-site-preview`
   from that run within seven days, before the rehearsal bundle expires.
2. Complete the installation and agent rehearsals using those exact archives, and run
   `python3 scripts/verify.py bootstrap --out <new-directory>` at C from a clean checkout on
   x86-64 Linux. Retain the original `dist/SHA256SUMS`, `candidate-build.json` and the
   bootstrap's `manifest.json` with the full private evidence. Complete its independent
   transcript and grader review, then run `scripts/release_evidence.py create` with the private
   record, review receipt and selected public client identities as the
   [rehearsal instructions](../../evals/agents/README.md#run-and-retain) describe. This freshly
   validates the private evidence and creates E with only the canonical public summary added
   to C. Inspect that summary and retain E through a separate evidence ref. Keep raw prompts,
   transcripts, project snapshots and graders private.
3. Dispatch the workflow again at C with the same tag and `evidence_commit` set to the full SHA of
   E. This run validates E and requires every rebuilt archive to equal the rehearsed one, which a
   tag would otherwise try first in public.
4. From a clean checkout at C, upload the downloaded `wizzy-site-preview` directory
   with the Wrangler upload command below and a candidate message. Run the preview
   probe below with the candidate directory and omit `--public`. Confirm sign-in
   using the maintainer's browser.
5. Confirm the tag and advertised language levels match C. Prepare the 1200 by 630
   site social card and set the repository's 1280 by 640 social preview. Complete the
   repository publication checklist and rotate any broader deployment credentials.

### 2. Approve the public archive

1. Check both GitHub environments before pushing the tag. Confirm that `production` accepts
   only the `main` branch and `v*` tags and requires the release owner to review deployments.
   Confirm that `release` accepts only `v*` tags and requires a reviewer for crates.io Trusted
   Publishing. Verify that administrator bypass is disabled wherever available.
2. Check the [Trusted Publishing](https://crates.io/docs/trusted-publishing/) settings of
   every crate in the [workflow](../../.github/workflows/release.yml) before tagging.
   Each must name `wizards-ecosystem/wizards-ink`, workflow `release.yml` and environment
   `release`. A rehearsal builds the crates without exercising their publish permissions.
   After the `release` environment review, the tag publishes the GitHub Release before the
   crates. An interrupted publication can leave only some versions on crates.io.
3. Rerun the private export against the reviewed record, review receipt and public client
   selection, and compare its exact bytes with E's summary. Verify that E's sole parent is C,
   its sole tree addition is `evals/agents/retained/v<version>/summary.json`, and it binds the
   exact rehearsal archives and bootstrap of C. The summary exposes the required matrix and
   hash commitments; the signer reviews the private execution, session freshness and reviewer
   independence that public hashes cannot establish.
4. Create a signed annotated tag directly on C with a signing key registered on GitHub.
   Verify the signature locally and check the tag name and target before pushing it. The
   repository protects release tags against replacement and deletion. The workflow
   requires GitHub to verify the signature and both environments to require reviewers.
   Put exactly one `Wizzy-Agent-Evidence: <full-lowercase-E>` line in the signed annotation.
   GitHub reads E from the verified signed payload and compares the complete rebuilt native
   and skill archive set with the rehearsed identities. The workflow retains
   `release-bundle-v<version>` for seven days. Review and approve `crates-io` in `release`
   before it makes the first public attestation, GitHub Release or crate publication.
   Once that job and the candidate preview pass, review and approve `approve-site`
   in `production`. This job attests and retains `wizzy-site` for 30 days.
   If a retry needs the native or skill archives after their one-day retention period,
   choose **Re-run all jobs** to rebuild them.

### 3. Upload and probe the exact archive

From a clean checkout at C, use a current authenticated GitHub CLI. Set `run` to the
successful tag workflow run ID, `tag` to its tag, `commit` to C, `level` to the released
language level, and `artifact` to a new directory path.

```sh
python scripts/fetch_release_site.py --run "$run" --tag "$tag" \
  --commit "$commit" --output "$artifact"
npx --yes wrangler@4.129.0 versions upload --config site/wrangler.jsonc \
  --assets "$artifact" --message "release $tag at $commit"
```

Set `preview` to Wrangler's immutable version URL. Provide `CF_ACCESS_CLIENT_ID` and
`CF_ACCESS_CLIENT_SECRET` from the private store to the probe's environment.
The probe checks the anonymous Access challenge and compares authenticated responses
with the archive.

```sh
node site/scripts/probe-deployment.mjs --origin "$preview" \
  --artifact-root "$artifact" --version "${tag#v}" --source-commit "$commit" \
  --language-level "$level" --public --expect-access
```

### 4. Promote

1. Turn off the Worker's Git builds under **Settings**, **Builds** in Cloudflare. A later build
   from `main` would replace the release and drop the `/versions/<semver>/` snapshot that the
   released skill names.
2. Promote the version ID checked in step 3 at 100 percent in the Worker deployment
   history. Verify the apex and both redirect schemes.

   ```sh
   node site/scripts/probe-deployment.mjs --origin https://wizzylang.org \
     --artifact-root "$artifact" --version "${tag#v}" --source-commit "$commit" \
     --language-level "$level" --public \
     --redirect-origin http://www.wizzylang.org \
     --redirect-origin https://www.wizzylang.org
   ```

3. Confirm the preview URL still requires Access and the repository homepage points to
   `https://wizzylang.org`. Retain the promoted and preceding version IDs, tested
   source SHA, deployment time, and probe results in the launch record.

## Roll back a bad release

Rollback changes the deployed version, not DNS or the Custom Domain.

1. Stop announcements and new releases. Preserve the failed workflow and probe output.
2. In the Cloudflare `wizzylang-site` deployment history, select the preceding known-good
   immutable version and deploy it at 100 percent. The equivalent Wrangler operation is
   `wrangler versions deploy <version-id>@100% --yes` with the scoped account and token.
3. Run the public probe against the version restored by that artifact. If the failure is
   specific to a new version snapshot, confirm the restored `/versions/index.json` and
   manifests byte for byte.
4. Open a corrective change. Never overwrite an immutable `/versions/<semver>/` path or
   rebuild an old tag with different bytes.

If the site exposes sensitive material, rollback alone may be insufficient because edge
and client caches can retain it. Detach the Custom Domain to stop serving the Worker,
preserve evidence, and follow the security-reporting process.

## Permanently take down a launched site

This operation is broader because public routing exists. Preserve the final artifact and
deployment record first.

1. Disable the Worker's Git builds in Cloudflare and stop production approvals in GitHub.
2. Detach the `wizzylang.org` Custom Domain from only `wizzylang-site`.
3. Delete only the zone-scoped `www.wizzylang.org` Redirect Rule and the `www` DNS record
   created for it. Do not delete the zone or domain registration.
4. Delete the preview Access application and its service token.
5. Delete `wizzylang-site`, revoke its Cloudflare build and upload credentials, and
   remove its production approval environment in GitHub.
6. Verify the apex no longer serves Worker content, `www` no longer redirects through the
   removed rule, the protected preview is gone, and no unrelated Cloudflare resource was
   changed.

If another host replaces Cloudflare, establish and verify that host before changing DNS,
then remove the old resources only after the DNS transition and cache window have passed.
