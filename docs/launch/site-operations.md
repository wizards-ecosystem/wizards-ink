# Wizzy website operations

This is the maintainer runbook for the Cloudflare and GitHub resources behind
`wizzylang.org`. It records the private staging performed on 2026-09-05, the remaining
launch procedure, rollback, and complete removal. It does not authorize publication;
[Gate 2](readiness.md#gate-2-public-preview) does that.

Never paste a Cloudflare credential into this file, an issue, a workflow input, or a
shell command. The identifiers below are not credentials.

## Current state

The site content is not public. The apex and `www` DNS records were not changed, no
Worker Custom Domain is attached, the Worker's production `workers.dev` route is off,
and Cloudflare Workers Builds is not connected. GitHub Actions is the only intended
builder.

The protected bootstrap preview is
`https://bootstrap-wizzylang-site.isaacdalelimb.workers.dev`. An anonymous request must
be redirected to Cloudflare Access, while the configured maintainer identity and service
token may reach it. The retained build has `noindex, nofollow`, and its `robots.txt`
disallows crawling.

The bootstrap used the account-wide Global API Key supplied for this one setup session.
It was cleared from the setup process and was not stored. Rotate it after setup and never
use a Global API Key in CI. All continuing automation uses the scoped credentials below.

### Cloudflare inventory

| Resource                   | Exact identity                                                          | Current configuration                                                                            |
| -------------------------- | ----------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------ |
| Zone                       | `wizzylang.org` (`0b294c1cccc911c12274a803796ca28e`)                    | Active; no apex or `www` record was added by this setup                                          |
| Account                    | `2ccbfc69a1fc102cc81f7eb267564966`                                      | The deployment token is restricted to this account                                               |
| Worker                     | `wizzylang-site`                                                        | Asset-only; `workers_dev=false`; preview URLs enabled; no script, route, or Custom Domain        |
| Initial Worker version     | `73ec737f-4d1c-4324-a0a4-f55b8e0fea9b`                                  | No public target                                                                                 |
| Retained bootstrap preview | `f0de9c9f-ab1a-40ee-928d-a3d249afa53e`                                  | Protected alias `bootstrap`; noindex site artifact                                               |
| Access application         | `Wizzy site previews` (`d801f93c-5a5f-4373-bcf5-add6e6f8899a`)          | Worker-preview destination; hidden from the application launcher; 24-hour session                |
| Access policy              | `Wizzy maintainer`                                                      | Allows the configured maintainer email                                                           |
| Access policy              | `Wizzy GitHub preview probe`                                            | Non-identity access for the exact service token                                                  |
| Access service token       | `wizzylang-site-github-probe` (`68603385-f6b8-4daa-aff1-3ac678baaec88`) | One-year lifetime from 2026-09-05; replace before it expires                                     |
| Deployment API token       | `wizzylang-site-github-deploy` (`13b86b1c8a652a6e9958cd1b9384efc0`)     | Only Workers Scripts Write on the named account; no DNS, Access, billing, KV, or route authority |

Do not broaden the deployment token to manage DNS or Access. Custom Domain, redirect,
and Access changes remain deliberate maintainer operations, independent from a release
artifact upload.

### GitHub and local inventory

The private repository has an empty environment named `production`. Its only deployment
branch policies are the `main` branch and `v*` tags. It has no environment secrets and no
required reviewer. GitHub Free, Pro, and Team allow required deployment reviewers only
for public repositories; retaining a private repository with this gate requires GitHub
Enterprise Cloud.

The scoped secrets are temporarily held for the current Windows user in Credential
Manager:

| Credential Manager target              | Username field          | Password field             |
| -------------------------------------- | ----------------------- | -------------------------- |
| `Wizzy.Cloudflare.WizzylangSiteDeploy` | Deployment API token ID | Deployment API token value |
| `Wizzy.Cloudflare.WizzylangSiteAccess` | Access client ID        | Access client secret       |

The repository configuration is owned by:

- `site/wrangler.jsonc`: asset directory and Worker identity;
- `.github/workflows/site.yml`: private/noindex site verification;
- `.github/workflows/release.yml`: candidate upload, protected route probe, immutable
  production upload, promotion, and public probes;
- `site/scripts/probe-deployment.mjs`: hosted-route, Access, indexing, Markdown,
  snapshot, TLS, and redirect assertions; and
- `site/README.md`: build and hosting contract.

The 2026-09-05 staging check built 249 pages and 744 static files and passed Astro
diagnostics, machine-documentation checks, internal-link checks, and the Wrangler asset
bundle dry run. This is setup evidence, not a release rehearsal or Gate 2 evidence.

## Finish the launch

Perform these steps for one reviewed candidate source commit C. Retain agent evidence
afterward in a separate commit E as described in the [rehearsal runbook](../../evals/agents/README.md).
Stop if a step fails; do not work around a gate or upload a locally modified replacement artifact.

### 1. Close the repository and release gates

1. Prepare the official candidate archives with a manual release workflow at C, omitting
   `evidence_commit` and leaving `deploy_preview=false`. Download the retained
   `release-rehearsal-v<version>` bundle. Complete the Gate 2 installation checks and the
   Codex and Claude Code rehearsal using those exact archives, then retain their original
   `dist/SHA256SUMS` and `candidate-build.json` with the rehearsal evidence in E. Inspect
   the synthetic prompts, complete transcripts, project snapshots, build provenance, and
   graders retained at E. Approve their publication before making the repository public;
   an evidence branch has the same visibility as the repository.
2. Confirm the intended `v<toolchain-semver>` equals the `wzi` workspace version and the
   released language level has a checked-in generated skill reference.
   Prepare the required 1200 by 630 site social card. Rasterize the canonical artwork
   separately at 1280 by 640 for the GitHub repository social preview and set that preview
   in repository settings.
3. Rotate the bootstrap Global API Key if that has not already happened. Confirm that no
   credential value exists in shell history, workflow logs, repository files, or issues.
4. Make the repository public as part of the coordinated Gate 2 change, applying every
   item under [Making the repository public](readiness.md#making-the-repository-public).
   If the repository must remain private, stop unless GitHub Enterprise Cloud has been
   enabled.

### 2. Protect the production environment

1. Add `limbwizard` as a required reviewer for the GitHub `production` environment.
   Enable “prevent self-review” only when a second authorized reviewer is available.
   Disable administrator bypass if the repository's plan exposes that control.
2. Recheck that only `main` and `v*` may deploy to the environment.
3. Copy the following values into environment secrets without displaying them in logs:
   `CLOUDFLARE_API_TOKEN`, `CLOUDFLARE_ACCOUNT_ID`,
   `CLOUDFLARE_ACCESS_CLIENT_ID`, and `CLOUDFLARE_ACCESS_CLIENT_SECRET`.
   `CLOUDFLARE_ACCOUNT_ID` is the account identifier in the inventory. Read the other
   values from the two Credential Manager entries.
4. Set repository variable `WIZZY_LANGUAGE_LEVEL` to the released level. Set
   `WIZZY_PREVIOUS_LANGUAGE_LEVEL` only when an immediately previous supported level
   exists. Set `WIZZY_AGENT_EVIDENCE_COMMIT` to the full lowercase SHA of E. Its record
   must name C, the intended release version, and those same advertised levels.
5. Run a secret-free configuration review: the deployment token must still have only
   Workers Scripts Write, and the Access service token must still be admitted only by
   `Wizzy GitHub preview probe`.

### 3. Rehearse the hosted candidate

Run the release workflow manually from the exact candidate branch:

```sh
gh workflow run release.yml \
  --ref main \
  -f tag=vX.Y.Z \
  -f language_level=X.Y \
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
4. Delete both temporary Windows Credential Manager entries after GitHub has the four
   protected environment secrets and a successful release proves they work:

   ```powershell
   cmdkey /delete:Wizzy.Cloudflare.WizzylangSiteDeploy
   cmdkey /delete:Wizzy.Cloudflare.WizzylangSiteAccess
   ```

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

## Remove the staged setup before launch

Use this only if Wizzy abandons Cloudflare hosting before an apex Custom Domain is
attached. Resolve each exact named resource in the Cloudflare dashboard before deleting
it; do not delete the `wizzylang.org` zone, registration, account, or any other Worker.

1. Delete any GitHub environment secrets if they were added, then delete the
   `production` environment. Leave unrelated environments and repository secrets alone.
2. Delete Access application `Wizzy site previews`.
3. Delete Access service token `wizzylang-site-github-probe`.
4. Delete Worker `wizzylang-site`, including its retained versions and aliases.
5. Revoke API token `wizzylang-site-github-deploy`.
6. Delete the two Credential Manager entries with the `cmdkey` commands above.
7. Remove the Worker workflow/configuration in a reviewed repository change; do not use a
   destructive Git reset in the shared working tree.
8. Verify the bootstrap preview no longer resolves, the exact resource names are absent,
   the GitHub environment is absent, and apex/`www` DNS still matches the state that
   existed before this setup.

## Permanently take down a launched site

This operation is broader because public routing exists. Preserve the final artifact and
deployment record first.

1. Disable release deployments by removing the four GitHub environment secrets.
2. Detach the `wizzylang.org` Custom Domain from only `wizzylang-site`.
3. Delete only the zone-scoped `www.wizzylang.org` Redirect Rule and the `www` DNS record
   created for it. Do not delete the zone or domain registration.
4. Delete the preview Access application and its service token.
5. Delete `wizzylang-site`, revoke its deployment API token, remove its GitHub
   environment, and remove any remaining local Credential Manager entries.
6. Verify the apex no longer serves Worker content, `www` no longer redirects through the
   removed rule, the protected preview is gone, and no unrelated Cloudflare resource was
   changed.

If another host replaces Cloudflare, establish and verify that host before changing DNS,
then remove the old resources only after the DNS transition and cache window have passed.
