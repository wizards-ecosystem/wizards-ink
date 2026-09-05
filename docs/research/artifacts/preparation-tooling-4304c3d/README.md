# Preparation tooling evidence at 4304c3d

This archive retains the completed release-workflow, snapshot-retention, and
deployment-probe reviews and the root integration gates from 2026-09-05. The base
commit is `4304c3d8e593e76b7ab1c9238d0c062f1ed5cba8`; the gates covered an
uncommitted preparation-tooling working tree identified by the retained source
maps. They did not test the bare commit or this later archive.

## Retained results

| Gate | Recorded result | Runtime and scope |
| --- | --- | --- |
| Rust | 1,485 passed, 0 failed, 3 ignored; fmt and Clippy passed | Windows; `cargo fmt --all`, all-target locked Clippy with warnings denied, `cargo test --locked` |
| Site | 40 tests passed; 250 pages and 746 files checked | Official portable Node 24.20.0; protected/noindex build, `SITE_URL=https://wizzylang.org`, `BASE_PATH=/` |
| Python | 62 script tests and 30 harness tests passed | Python 3.14.3 on Windows |
| Workflows | All three workflow files passed | actionlint 1.7.12, exact tool digest retained |

The individual JSON records and raw logs under `gates/` preserve commands, exit
codes, elapsed times, and log hashes. Elapsed times are observations from this
machine, not performance comparisons. These local checks do not supply missing
Linux/macOS CI execution or a live deployment result.

## Source identity

- `reviews/` contains the three original review trees byte for byte, including
  their historical limits, before copies, patches, and logs. `inputs/` and
  `outputs/` add exact source material for the recorded review hashes. Where a
  later edit changed a file, the historical bytes were reconstructed from the
  retained before copy and patch, then checked against the original digest.
  `review-source-verification.json` records all 32 verified source identities and
  their derivation. Reconstruction does not rerun a test or create new review
  independence.
- `gates/` preserves the root test-time maps unchanged: 1,533 Rust inputs, 587
  site inputs, and three actionlint workflow hashes. The Rust and site records
  report stable inputs across their runs. There was no separate Python
  pre-command source map; none has been invented here.
- `final-inputs/` contains 64 source and configuration files for reviewing the
  packaging, rehearsal, probe, snapshot, and skill-install logic. Its matching
  `final-inputs.json` is an archive-time map. Where an original site or workflow
  map includes a file, the record explicitly joins that test-time digest. Python
  sources remain archive-time copies, not retroactive test-time attestations.
  This is a source review bundle; it does not duplicate every compiler fixture,
  canonical document, or dependency needed to rerun the repository gates.
- `gate-input-comparison.json` records an additional read-only archival check:
  all 1,533 Rust inputs still matched, while two of the 587 site inputs had
  changed after the gate (`docs/design/tooling.md` and
  `docs/research/audit-suite-integration-2026-09-05.md`). This archive and later
  documentation/index edits are also outside the original site input set.

Some historical records retain absolute Windows paths to identify the actual
execution. Source copies and archive paths are relative and portable. No
binaries, build outputs, `node_modules`, credentials, or deployment artifacts
are included. The portable Node identity record preserves its official archive
checksum without copying Node itself.

## Review boundaries

The release review checked trusted source commit C versus evidence commit E,
the complete archive comparison before public attestation/publication, the
explicit private/manual unverified mode, and shared strict SemVer handling. It
found and repaired Worker aliases that could not represent SemVer and a
production check that assumed an unavailable pnpm bootstrap. The final aliases
use full C and fit the actual Worker DNS label. Later probes are a separate
review stage, with their own exact outputs retained.

Snapshot retention verifies downloaded payloads before creating the retained
version, commits its index after each complete version, and accepts an existing
directory on retry only after verifying its exact contents. The original
focused tests used Node 22.13.1 and did not validate the workflow's pinned Node
24. The final root gate supplies separate Node 24 evidence for its own source
map. Retention assumes one writer; it is not a concurrent-writer or filesystem
power-loss proof.

Deployment probes require a trusted supplied workflow artifact plus exact
version, C, and language level in both protected and public profiles. They
compare the entire index and requested manifest bytes, hash every requested
snapshot payload, and compare the homepage and selected current assets. They
do not check every current HTML/CSS/JS asset or every historical payload. The
caller remains responsible for obtaining the checked workflow artifact; a
self-authored manifest is not public-release evidence. Tests use mock requests
and ordinary local fixtures. There was no live Cloudflare, Access, TLS, or
redirect probe and no deployment during this review.

The actual temporary Codex/Claude skill-install test uses the local locked
`skills@1.5.23` CLI with `DO_NOT_TRACK=1`. Static package-path review found that
local input avoids GitHub downloads/privacy lookup and that this variable
disables audit and telemetry calls. The record does not claim a packet capture.
Dependency installation remains a separate prerequisite; the retained final
installation check used the populated cache with `--offline --frozen-lockfile`.

## Verify the archive

From this directory, run `py verify_archive.py` on Windows or
`python3 verify_archive.py` elsewhere. It reads the archive, verifies every
listed file and review-source digest, and refuses unlisted files. The manifest
does not hash itself. This verifies retention integrity, not execution
provenance or the truth of a self-authored evidence record.

The archival verification script and this README were written after the gates.
They are not represented as gate inputs. Original commands were run through
the agent tool sessions; their command arrays and logs are retained, without
inventing a historical standalone runner script.
