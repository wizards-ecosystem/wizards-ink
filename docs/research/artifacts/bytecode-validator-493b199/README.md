# Structural bytecode validator evidence

This is the isolated validator overlay on `493b1996913a2d3c964a425b8e915bf53c929bb1`,
with reviewed patch SHA-256 `13cb34aeaed3b7634731d93702eb78dad162673896b12164c88e2671310a3733`.
It covers five source paths and seven new unit tests. The frozen Windows GNU gate used
Rust/Cargo 1.97.1: formatting and all-target Clippy passed, then **1,510 tests passed,
0 failed, 3 ignored** across 65 result summaries. Root's later Core/scalar work and
combined gate are outside this archive.

The private validator checks register and pool bounds, metadata alignment, body maps,
call windows, branch destinations, and the ownership pass's unwind side input before
and after that pass. It preserves compact resource masks and the internal body-end
sentinel. It does not prove initialization, resource/scalar facts, capture arity,
nominal field shape, semantic equivalence, native translation correctness, or cost.
G-023 and Foundation are not declared complete here.

`archive.json` inventories every stored file except itself. Its logical-file map
preserves the original evidence names; identical before/after maps share one gzip
payload without losing either recorded identity. All raw focused/full logs, four
attempt records, their input maps, the exact patch, source hashes, scripts, and scoped
review are retained. The first focused attempt records two repaired Rust author
errors. The final gate includes the correction from inline task source to an existing
classified fixture; the earlier focused integration record precedes that correction.

The input maps cover 3,139 tracked repository files plus the two new verifier files,
with target artifacts excluded. They bind the original isolated working tree, not the
later root tree. In particular, the owner's `verify/tests.rs` had CRLF bytes. Its
exact raw source is retained as a gzip payload; the patch contains its equivalent LF
text. Root's LF import is not relabeled as owner-gate input. The other four postimages
reconstruct exactly from the patch and the available base Git commit; duplicate source
and base copies are omitted. The retained original review describes its original
target-directory layout, which included those now-reconstructible copies.

Run from a checkout containing the base commit:

```text
py docs/research/artifacts/bytecode-validator-493b199/verify_archive.py
```

Alternatively supply `--repo PATH`. The verifier checks the exact actual file inventory,
stored/decoded hashes, all gate/log/map joins, recorded test counts, the base's source
hashes, and the five patch postimages against original test-time bytes. It applies the
patch only inside a temporary directory; it does not edit the checkout or run a compiler.
Verification requires Python and local Git history and performs no network operations.
