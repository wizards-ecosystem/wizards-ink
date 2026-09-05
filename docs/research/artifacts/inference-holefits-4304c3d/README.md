# Hole-fit ownership evidence, 2026-09-05

Commit `4304c3d8e593e76b7ab1c9238d0c062f1ed5cba8` moves hole-fit selection,
shape matching and ranking into one checker owner. The API retains session lookup,
cursor insertion and public response construction. This completes the bounded
hole-fit portion of G-022; probe/recovery and pattern ownership remain open.

## Examined source and population

The before pass used `1c23e98b3729a5fd8c2f6cec34758ba69c297fe4`. The after pass
and final gate used that base plus the seven files in [source-map.json](source-map.json),
before the implementation commit was created. Each retained source copy matches both
its gate hash and its eventual committed Git blob byte-for-byte. The [provenance](provenance.json)
records the source distinction, review and limits; [archive.json](archive.json) hashes
every retained file other than itself.

The self-contained [inputs](inputs.json) contain 950 base-commit embedded programs,
one layout fixture and two generated ranking cases. All 951 committed source texts
were compared as explicit UTF-8 bytes with the base commit's Git blobs. Each source
is checked independently with the prelude. The fixed population contains 24 cases
with 29 written holes and four explicit cursor queries, of which three return answers.

The [harness](harness.rs) captures complete `holes`, `fits`, `context_for` and
diagnostic JSON responses. Its before and after payloads are byte-identical:
1,757,920 bytes, SHA-256
`9dff6b44560547850f04304d40724e5ce09d2b5f7a2a661c240a57a40a3475ed`.
Their common bytes are retained once as deterministic [gzip](queries.jsonl.gz),
with a zero modification time. The first successful implementation's query payload
is also identical and shares this copy.

These 953 query cases are distinct from the historical 947 complete ModuleTables
snapshots. This archive claims no project-graph parity, runtime execution,
performance parity, cross-platform result or completed foundation/public gate.

## Checks and review follow-up

The final [validation](validation.json) records clean formatting, all-target Clippy
with denied warnings, and **1,485 passed, 0 failed, 3 ignored** workspace tests.
Complete raw logs are retained. The [focused checks](focused.json) record nine
owner tests and 22 public-hole integration tests, including the ordinary-thread
20,000-deep shape regression. Contracts cover independent wildcards, structural and
nominal identity, exact effect membership, enclosing names, arity, ranking, stable
ties, the final 20-result cap, and written/cursor-hole agreement.

The [first attempt](attempt-1/validation.json) failed the fixture-organization gate
for two new inline Wizzy programs. They were moved into classified fixtures; the
failure and its complete logs remain retained. Source copies from that failed
attempt were not captured. The [first complete implementation](attempt-2-2026-09-05-before-prefilter/validation.json)
passed 1,484 tests and exact query parity; its seven source copies and complete
logs are also retained.

Independent review then identified extra type lookup and cloning for candidates
excluded by name or effects. The [follow-up](prefilter-followup.patch) gives the
checker one `accepts(name, effects)` predicate, consulted before API lookup and
reused defensively by `consider`. This restores the earlier expensive-work skip
order. Admitted candidates repeat the cheap predicate; no cost-parity claim is
made. Exact query comparison, focused checks and the full gate were rerun after
that change. The parent independently reviewed the final source, hashes, query
bytes and committed inputs before integration.

## Reproduction

Run `py -3.14 verify.py` from this directory to check the archive's hashes, common
payload, source map, input population and recorded test totals without compilation.

For a fresh query run, use a separate checkout of the base or implementation commit.
Copy `harness.rs` to `crates/wizc/examples/hole_fit_parity.rs`, then run from that
checkout, supplying absolute archive/output paths:

```text
cargo run -p wizc --example hole_fit_parity --locked -- <archive>/inputs.json <output>/queries.jsonl
```

Remove that temporary example after the query run. Compare the result with the
decompressed `queries.jsonl.gz`. The retained [prepare script](prepare.py) records
the original input construction; it reads checkout bytes from the base commit's
fixed path list, so use the retained input bytes for comparisons across platforms.

In the implementation checkout, the original [gate script](validate.py) expects this evidence layout under
`target/hole-fit-parity`. To rerun it, copy the archive there and decompress the
common payload into both `before.jsonl` and `after.jsonl`. It compares those retained
bytes, then runs format, Clippy and workspace tests and checks source stability.
It does not run the query harness itself. Its historical `baseCommit` field records
the checkout HEAD at execution; [provenance.json](provenance.json) binds the original
uncommitted overlay to the later implementation commit. Preserve this archive and
write any new run's evidence in the separate checkout.
