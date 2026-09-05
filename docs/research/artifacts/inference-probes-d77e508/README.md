# Inference probe and recovery ownership evidence

This archive binds the reviewed probe/recovery ownership extraction to source
commit `d77e508ef8f2fbda79ffa7e744e349696a9b6c5c`, based on
`4304c3d8e593e76b7ab1c9238d0c062f1ed5cba8`. The source commit contains exactly
the 13 reviewed paths: 12 resulting files and one deletion. Staged Git blobs were
checked byte for byte against the frozen source copies before committing.
`commit-record.json` retains the resulting Git identities. The archive itself is
prepared afterward and is not part of the tested source tree.

## Scope and result

`Probes` owns candidate state, checkpoint data, recovery journals, observed-use
history, taint and viability. One composed snapshot policy remains in the central
checker transaction registry. Operation-local `Recovery` owns source/declaration
analysis and returns its ordered report to the checker adapter. Neither owner
imports `Checker` or `Walk`. Candidate viability order, prefix cursor boundaries,
hole marking, obligation order, and restore/rollback/callback order are preserved.
The ordinary pattern-owner extraction and its separate binding-name correction
are outside this commit.

The frozen working tree passed `cargo fmt --all`,
`cargo clippy --all-targets --locked -- -D warnings`, and `cargo test --locked`:
**1,492 passed, zero failed, three ignored**, across 65 result groups. The focused
inference run passed 38 tests, including seven new owner regressions and one
relocated existing depth regression. Actual tools were Rust/Cargo 1.97.1 on
Windows 11, host `x86_64-pc-windows-gnu`. Logs, commands, tool output and source
maps are retained. This is local Windows evidence, not a cross-platform CI claim.

Both complete-table comparisons cover the same 956 cases: 951 committed
standalone programs and five existing project graphs, including every module and
prelude table plus syntax diagnostics. The serializer exhaustively handles
`ModuleTables`, `BodyInfo` including `param_bounds`, and `ClosureInfo`; only
unordered containers are normalized.

| Capture generation | Before/after SHA-256 | Raw bytes each |
| --- | --- | ---: |
| Original fixture-path names | `b4990ee9b6511d0b98ebba31c530596ce4e190fd0cb85127332bfdacef9f997e` | 2,458,371 |
| Corrected canonical logical names | `4101244f47deb53656c9357efb2486fca4b45f60b5a3b69063cf5e730a9a0717` | 2,196,177 |

Each generation is byte-identical before and after. The corrected setup retains
the original source paths, exact source bytes, hashes, order and entry indices,
but passes `main.wzi` or `<module name>.wzi` as the logical filename. Expanding the
deduplicated tables shows exactly 962 filename-diagnostic occurrences removed;
every other table field and syntax diagnostic is unchanged. Both captures report
successful completion and unchanged source maps. Original evidence is retained,
not replaced by the correction.

## Contents and verification

- `evidence/` preserves all 60 files from the frozen evidence directory: the
  original 44 payloads, their manifest, the canonical supplement, and its
  59-payload manifest. Source overlays, the frozen patch, capture/full-gate
  scripts, exact inputs, output tables, logs and source maps are included.
- `reviews/` preserves both root readbacks unchanged. The first readback predates
  the canonical supplement and correctly says it was pending; the second records
  its independent acceptance.
- `staged-verification.json`, `commit-record.json` and `committed.patch` bind the
  accepted frozen files to the actual source commit.
- `archive.json` inventories every stored file except itself. Large JSON/log
  payloads use gzip with an additional original path, byte count and SHA-256.
  Decompression reproduces the original bytes; no historical payload is omitted.

Run the portable, standard-library-only verifier from any directory:

```sh
python path/to/inference-probes-d77e508/verify_archive.py
```

With a repository containing the source commit, also bind the overlays and patch
to Git objects:

```sh
python path/to/inference-probes-d77e508/verify_archive.py --git-root path/to/repository
```

The verifier rejects missing or unexpected files, duplicate or unsafe inventory
paths, symlinks, stored/decoded hash mismatches and inconsistent historical
inventories. It checks both parity generations, capture provenance and review
bindings without running compiler inputs. To restore the exact evidence tree for
the preserved capture helpers or canonical verifier, add
`--restore-evidence path/to/new-directory`; the destination must not exist.
On Windows, `py` may be used instead of `python`.

## Evidence boundaries

The pre-commit `summary.json` still says `committed: false`; that historical fact
is deliberately unchanged. `commit-record.json` records the later commit. No
claim is made that this subsequently written README or archive was included in
the Rust gate. Finite table parity supports this exact population, rather than
proving all possible programs equivalent. Recovery now buffers an ordered report
before applying journal updates; no allocation or performance parity is claimed.
No historical crash probes or known failure programs were run. No publication,
deployment or remote push is part of this record. The inventory provides local
integrity checks, not a signed external attestation.
