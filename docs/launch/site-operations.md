# Wizzy website operations

This is the maintainer runbook for the Cloudflare and GitHub resources behind
`wizzylang.org`: the launch procedure, rollback and take-down. It does not authorize
publication; the checklist of
[ADR-0235](../decisions/0235-the-repository-goes-public-when-a-checklist-holds-and-work-lands-on-main-continuously.md)
and [Gate 2](readiness.md#gate-2-public-preview) do that.

Never paste a Cloudflare credential into this file, an issue, a workflow input, or a
shell command. Account, zone, token and Access identifiers are kept in the maintainer's
private record, not in the repository.

## Current state

The site is not deployed. The apex and `www` DNS records are not changed, no Worker Custom
Domain is attached, the Worker's production `workers.dev` route is off, and Cloudflare
Workers Builds is not connected. GitHub Actions is the only builder. A deployed preview
sits behind a Cloudflare Access application, which redirects an anonymous request; the
build carries `noindex, nofollow` and its `robots.txt` disallows crawling.

The deployment token has only Workers Scripts Write on the one account. Do not broaden it to
manage DNS or Access. Custom Domain, redirect, and Access changes remain deliberate
maintainer operations, independent from a release artifact upload.

The repository configuration is owned by:

- `site/wrangler.jsonc`: asset directory and Worker identity;
- `.github/workflows/site.yml`: site verification;
- `.github/workflows/release.yml`: candidate upload, protected route probe, immutable
  production upload, promotion, and public probes;
- `site/scripts/probe-deployment.mjs`: hosted-route, Access, indexing, Markdown,
  snapshot, TLS, and redirect assertions; and
- `site/README.md`: build and hosting contract.

## Finish the launch

Perform these steps for one reviewed candidate source commit C. Retain agent evidence
afterward in a separate commit E as described in the [rehearsal runbook](../../evals/agents/README.md).
Stop if a step fails; do not work around a gate or upload a locally modified replacement artifact.

### 1. Close the release gates

1. Prepare the official candidate archives with a manual release workflow at C, omitting
   `evidence_commit` and leaving `deploy_preview=false`. Download the retained
   `release-rehearsal-v<version>` bundle. Complete the Gate 2 installation checks and the
   Codex and Claude Code rehearsal using those exact archives, then retain their original
   `dist/SHA256SUMS` and `candidate-build.json` with the rehearsal evidence in E. Inspect
   the synthetic prompts, complete transcripts, project snapshots, build provenance, and
   graders retained at E before E is pushed; a branch in a public repository is public.
2. Confirm the intended `v<toolchain-semver>` equals the `wzi` workspace version and the
   released language level has a checked-in generated skill reference.
   Prepare the required 1200 by 630 site social card. Rasterize the canonical artwork
   separately at 1280 by 640 for the GitHub repository social preview and set that preview
   in repository settings.
3. Rotate any Cloudflare credential that was ever broader than the deployment token's scope.
   Confirm that no credential value exists in shell history, workflow logs, repository
   files, or issues.
4. Confirm the repository checklist of
   [Making the repository public](readiness.md#making-the-repository-public) still holds at C.

### 2. Protect the production environment

1. Add the release owner as a required reviewer for the GitHub `production` environment.
   Enable “prevent self-review” only when a second authorized reviewer is available.
   Disable administrator bypass if the repository's plan exposes that control.
2. Recheck that only `main` and `v*` may deploy to the environment.
3. Copy the following values into environment secrets without displaying them in logs:
   `CLOUDFLARE_API_TOKEN`, `CLOUDFLARE_ACCOUNT_ID`,
   `CLOUDFLARE_ACCESS_CLIENT_ID`, and `CLOUDFLARE_ACCESS_CLIENT_SECRET`.
   Read the values from the maintainer's private record.
4. Set `WIZZY_AGENT_EVIDENCE_COMMIT` to the full lowercase SHA of E. Its record
   must name C, the intended release version, and the levels `wzi levels` at C reports,
   which are the ones the release advertises.
5. Run a secret-free configuration review: the deployment token must still have only
   Workers Scripts Write, and the Access service token must still be admitted only by the probe policy.

### 3. Rehearse the hosted candidate

Run the release workflow manually from the exact candidate branch:

```sh
gh workflow run release.yml \
  --ref main \
  -f tag=vX.Y.Z \
\
  -f evidence_commit=FULL_EVIDENCE_COMMIT_SHA \
  -f deploy_preview=true
```

Replace `FULL_EVIDENCE_COMMIT_SHA` with E. Approve the environment only after checking
that the workflow source is C and the rehearsal validated E. The workflow must build
and retain the noindex artifact, upload a new immutable Worker version, and probe its
Access-protected version URL. Check the reported candidate URL both anonymously and with
the maintainer login. Anonymous access must not return the site.

Retain the workflow's `agent-rehearsal-identity` artifact and summary, which bind C, E,
the version, validation status, candidate workflow provenance, expected archive map, and
deterministic evidence archive digest. The trusted
validator at C reads only the versioned evidence subtree from E and executes no evidence
code. An earlier manual build may omit `evidence_commit` to prepare artifacts; its
`not-required-unverified` result does not close the agent gate. Manual input is independent
of the public-tag evidence variable.

### 4. Attach the public routes

Do this only after the candidate and human release review pass. Attaching the apex makes
the current noindex bootstrap deployment reachable immediately, so treat this step as the
beginning of publication and proceed directly to the tag promotion.

1. In Cloudflare Workers & Pages, open `wizzylang-site` and add
   `wizzylang.org` as a Worker Custom Domain. Do not create a second Worker, Pages
   project, Worker route, or Cloudflare build.
2. Add one proxied `www` DNS record in the `wizzylang.org` zone and one zone-scoped
   Redirect Rule. It must redirect both HTTP and HTTPS requests from
   `www.wizzylang.org` to `https://wizzylang.org`, preserving the full path and query
   string. It must not match any other hostname.
3. Leave the production `workers.dev` route disabled and leave preview URLs behind the
   existing Access application.
4. Confirm that the apex currently returns the expected noindex bootstrap and that `www`
   performs a 301 or 308 redirect to the same path on the apex. If either routes
   elsewhere, detach what was just added and stop.

### 5. Promote the tag

Push the reviewed tag. Do not dispatch a substitute production deployment manually:

```sh
git tag -s vX.Y.Z -m "Wizzy vX.Y.Z"
git push origin vX.Y.Z
```

The tag workflow must validate E against C and compare the complete rebuilt native/skill
archive set with the retained candidate manifest before any public artifact attestation,
GitHub Release, or crates.io publication. Any byte difference blocks promotion; resolve
the build difference and repeat the candidate process. It must then publish the release and
crates, download the exact checked public site artifact, upload it as an immutable Worker
version, probe the version URL through Access, promote that version by its unique tag, and
then probe the apex, redirect, TLS, sitemap, robots policy, Markdown routes, and versioned
snapshots. Publication is incomplete until every job is green.

After the first green public deployment:

1. Download the checked `wizzy-site` artifact from the exact release workflow run to
   `site/dist` on a clean machine. Use that run's trusted source commit and language
   level, then run the public probe:

   ```sh
   node site/scripts/probe-deployment.mjs \
     --origin https://wizzylang.org \
     --artifact-root site/dist \
     --version X.Y.Z \
     --source-commit <40-character-source-commit> \
     --language-level 0.1 \
     --public \
     --redirect-origin http://www.wizzylang.org \
     --redirect-origin https://www.wizzylang.org
   ```

   Both protected and public probes require this checked artifact and exact release
   identity. They compare the deployed index and requested manifest byte for byte,
   hash every requested version payload, and compare the homepage and selected
   current machine-documentation assets to the artifact. This does not verify every
   HTML, CSS, or JavaScript asset or every historical version payload. The artifact
   must come from the trusted workflow; a locally authored manifest is not release
   evidence. Access probes also require anonymous denial followed by successful
   credentialed content checks; credentialed requests reject redirects and have
   deadlines.

2. Confirm an anonymous preview URL is still blocked by Access.
3. Set the GitHub repository homepage to `https://wizzylang.org`.
4. Delete every local copy of the four credentials after GitHub has the four protected
   environment secrets and a successful release proves they work.

5. Record the promoted Worker version ID, deployment time, release SHA, route checks,
   and preceding rollback version in the retained launch record.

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

1. Disable release deployments by removing the four GitHub environment secrets.
2. Detach the `wizzylang.org` Custom Domain from only `wizzylang-site`.
3. Delete only the zone-scoped `www.wizzylang.org` Redirect Rule and the `www` DNS record
   created for it. Do not delete the zone or domain registration.
4. Delete the preview Access application and its service token.
5. Delete `wizzylang-site`, revoke its deployment API token, remove its GitHub
   environment, and remove any remaining local copies of the credentials.
6. Verify the apex no longer serves Worker content, `www` no longer redirects through the
   removed rule, the protected preview is gone, and no unrelated Cloudflare resource was
   changed.

If another host replaces Cloudflare, establish and verify that host before changing DNS,
then remove the old resources only after the DNS transition and cache window have passed.
