# Website-only preview operations

This checklist is separate from the versioned release runbook. It does not authorize
a repository visibility change, release, tag, crate publication, or domain change.

1. Review the exact source commit and the built website. Build with `SITE_PUBLIC=preview`,
   `SITE_URL=https://wizzylang.org` and `BASE_PATH=/`, with `WIZZY_DOCS_VERSION` and
   `WIZZY_LANGUAGE_LEVEL` unset. Run the internal links check in the same mode. Confirm
   the three intended canonical URLs, machine exports and local 404 fallback.
2. Keep an immutable copy of that `dist/`. Generate a sorted `SHA256SUMS` **outside**
   `dist/`, with one line per regular file: lowercase SHA-256, two spaces, and a path
   relative to `dist/` with no leading `./`. Record the full source commit and the
   SHA-256 of `SHA256SUMS` with the archive. Do not rebuild or swap the archive after
   review.
3. Before uploading, verify that the existing Cloudflare Access policy covers every
   version URL of the intended asset-only Worker, including new versions. Version
   URLs can be publicly readable even when the default `workers.dev` route is disabled.
   Stop if the protection or authorized access cannot be confirmed. An authorized
   operator can then upload **only** the checked `dist/` as an immutable Worker
   version, without promoting it or attaching any public route. Keep the version ID
   and any previous deployment ID. Use the existing `site/wrangler.jsonc`.
4. Probe the immutable version URL before any exposure. Use only the operator’s authorized
   Access service credentials and omit credential values from arguments, files, and logs:

   ```sh
   node site/scripts/probe-site-preview.mjs --origin "$preview" \
     --artifact-root "$artifact/dist" --manifest "$artifact/SHA256SUMS" \
     --manifest-sha256 "$manifest_sha256" --expect-access
   ```

   All reviewed routes must reject anonymous access and match the retained bytes when
   authenticated. The probe checks the public-intended robots, sitemap, social card,
   and machine exports, and requires `/versions/index.json` and withheld docs to
   return 404. The existing versioned probe requires a release snapshot and must not
   be used for this artifact.

5. Promote that same version only after protected review and approval for public
   exposure. Follow the [main operations runbook](../docs/launch/site-operations.md)
   for the authorized apex and `www` routes. Rerun the site-only probe on
   `https://wizzylang.org` **without** `--expect-access`, verify both `www` redirect
   schemes preserve paths and queries, and confirm the version URL still requires
   Access. The public apex must return HTTP 404 at `/versions/index.json`.
6. If a check fails after promotion, restore the previous approved version and probe
   it. If no previous version exists, withdraw only the newly attached public route
   through the approved rollback process. Leave other DNS and Access policies alone.
