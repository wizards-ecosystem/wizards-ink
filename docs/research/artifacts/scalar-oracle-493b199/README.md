# Independent scalar oracle: base 493b199 plus recorded overlay

The final local gate passes **1,505 tests, zero failures and three ignored tests**
across 66 result groups. Two scalar tests execute 828 independent expected-value
vectors across 20 operations on tree/VM and complete native functions. This packet
retains that bounded G-023 slice; it establishes no Core reference, mutation score,
per-pass invariant, native translation proof, or closed Foundation/launch gate.

## Sources and review

[source-readback.json](source-readback.json) and the lossless
[scalar.patch.gz](scalar.patch.gz) bind exactly five paths: the Rust integration
test, JSON vectors, Wizzy function template, Python vector generator, and one CI
line invoking the generator's `--check`. The patch retains exact raw line endings.
Four files are new; the CI file is changed relative to committed base
`493b1996913a2d3c964a425b8e915bf53c929bb1`.

The [compiler input map](first-gate/compiler-inputs.json.gz) has 1,543 paths.
An archive-time Git-blob comparison found that all 1,540 preexisting paths match
the base exactly, with only the three new crate test/fixture files added. Runtime
compiler source is unchanged. The recorded aggregate is
`6fd0785706a4c7e5ad9de86a7978ea679e368b1180dff63c0a8b9bedbe441464`.
Both full-gate attempts supplied identical maps and record source stability; one
exact compressed map copy serves both. The generator and CI are outside that
compiler-map scope and are bound by the patch and review hashes instead.

This is **base plus an uncommitted scalar overlay at gate time**, not a test of pure
493b199 or a fabricated later commit. The map is not a whole-workspace snapshot:
tests also read documentation and other files outside it. No missing pre-command
or continuous test-time attestation is invented. Later Core, validator, final-doc
and combined-gate work is outside this archive.

The initial [independent review](review/README.md), its
[readback](review/readback.json), and the separate
[follow-up](review/followup-readback.json) remain distinct. Every JSON expectation
was independently recomputed with exact rational truncation and integer arithmetic.
The follow-up binds the final Rust assertion for exact newline-terminated output
and the CI generator check. Review is static evidence; it receives no execution
credit. The final full gate binds the current three crate-file hashes. Earlier
focused records do not contain their own compiler input maps and are not promoted
to pre-command source attestations.

## Observations and limits

[focused.json](focused/focused.json) retains successful vector regeneration checking
and the two scalar tests, with exact logs. [additional-checks.json](focused/additional-checks.json)
retains focused Clippy and workflow-lint observations.

The [successful full gate](successful-gate/gate.json) records fmt, all-target
warning-denying Clippy, and `cargo test --locked`, in that order. Its
[test log](successful-gate/test.log.gz) independently recounts to 1,505/0/3.
The raw log SHA256 is
`b75ea91352c6ee7188d957b027352b9195883b12336d8490bd1f2a75789218ec`.

The [first attempt](first-gate/gate.json) is preserved unchanged: testing exited
101 because the newly written research note lacked its research-index entry.
Root supplied that entry before the successful rerun. The original wrapper
counted only successful groups and reported 801/0/2 across 27 groups. The exact
[failed log](first-gate/test.log.gz), including its law-test group, instead gives
**803 passed, one failed, two ignored across 28 groups**. The derived
[reconciliation](reconciliation.json) records both figures without rewriting the
failed observation. No compiler input changed between those attempts.

[tools/readback.json](tools/readback.json) records archive-time version queries,
each with a 15-second command timeout. It observes Rust/Cargo 1.97.1 and Rust host
`x86_64-pc-windows-gnu`; this is not proof of tool versions at the earlier gate
invocations. The earlier gate/focused records supply elapsed durations but no
configured process timeout or memory ceiling. Those durations are not controlled
benchmark results. No release binary or new compiler execution was produced by
archive assembly or verification.

The [hosted readback](hosted/readback.json) addresses committed base 493b199,
before this scalar overlay. Its retained CI/site job lists show zero executed
steps; Windows/site annotations report billing or spending-limit failure. They
provide no hosted scalar or cross-platform pass. Other hosted gates remain open.

## Integrity verification

[archive.json](archive.json) inventories every payload, including the verifier and
its tests, with stored and decoded byte counts/hashes. Only the root inventory
excludes itself; an unlisted nested `archive.json` is rejected. The verifier also
checks patch postimages, source/review/map joins, both gate recounts, raw log
identities, vector population and hosted/tool readbacks. The inventory is an
integrity map anchored by a separately retained hash or eventual commit, not a
signature.

```text
py -B docs/research/artifacts/scalar-oracle-493b199/verify_archive.py
py -B docs/research/artifacts/scalar-oracle-493b199/verify_archive.py --repository .
py -B -m unittest discover -s docs/research/artifacts/scalar-oracle-493b199 -p test_verify_archive.py
```

The optional repository check reads committed base Git blobs and reconstructs all
five exact postimages. It neither executes source nor depends on current checkout
bytes. The four entirely new files can also be reconstructed and checked from the
portable archive alone; the CI patch requires the base blob for full reconstruction.
