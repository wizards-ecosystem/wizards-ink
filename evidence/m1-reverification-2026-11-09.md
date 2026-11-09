# M1 re-verification, 2026-11-09

The release delegate named under [ADR-0167](../docs/decisions/0167-the-integrator-declares-m1-rows-as-release-delegate.md)
re-verified M1 at `4d1e997c` and `d09325c8` on 2026-11-09, and accepts responsibility for this record.
It declares nothing new. M1 and its rows stay held as the
[declaration of 2026-10-29](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/milestone-declarations-2026-10-29.md)
states; this record shows that the tree after the source coherence pass still carries the evidence
that declaration was made on. It is evidence, not law
([ADR-0174](../docs/decisions/0174-evidence-lives-outside-the-tree-and-a-declaration-is-a-page-plus-a-tag.md)).

## What the re-verification binds

| Binding | Value |
| --- | --- |
| Declared revision | `80cf76c5a08f1883b03ecf58830ef476187fe1a0` (M1 held, 2026-10-29) |
| Pass base | `076dd04d733f856592674f2b714c4d3fe214925e`, tag `source-coherence-base-20261031-076dd04d733f` |
| Re-verified revision | `4d1e997c066cfa69c26292061069da0bd0110f9f`, and `d09325c88f60e8c466a3ec46ec8ede95cb49bb1c` for Miri |
| Merge run | `scripts/check.py --tier merge --base 71d31cc4` on Linux-6.1.0-52-amd64-x86_64-with-glibc2.36 with Python 3.13.7 and Node 24.20.0: 18 checks pass, `cargo test --locked` 4,177 passed, 0 failed, 4 ignored; [merge-4d1e997c](artifacts/merge-4d1e997c/manifest.json), SHA-256 `80262f1a4d2760e5f58dc7c790f36295344b34ebc711f5057e99902fd86f8964` |
| Nightly run | compiler-memory, asan, soak, coverage and fuzz pass on the same host, 2026-11-09 05:00 to 08:49 UTC; [nightly-4d1e997c](artifacts/nightly-compiler-memory+asan+soak+coverage+fuzz-4d1e997c/manifest.json), SHA-256 `f2dbce1d35105876206a641c464bd2d733b297bc6b4b273def605c66bc364f9a` |
| Miri run | at `d09325c8` on the same host, 2026-11-09 17:02 to 21:19 UTC: the coverage gate reaches all 51 unsafe blocks in scope, `wizrt` and the 126 selected `wizc` tests pass under Miri; [nightly-miri-d09325c8](artifacts/nightly-miri-d09325c8/manifest.json), SHA-256 `4cfb65b704a8649eeff41936d4004a222297ead393906e83f7a5bb86f2170df6` |
| CI | GitHub Actions run 42539963030 at `4d1e997c`: the nine push jobs pass on the self-hosted laptop runner, and the site workflow's run 42539963027 passes |
| Compatibility promise | None. The tree is in greenfield incubation under [ADR-0126](../docs/decisions/0126-stability-is-earned-in-stages.md). |
| Artifacts | None released. |
| Public wording | None changes. |

## Why there are two revisions

Miri at `4d1e997c` stopped on an unsupported operation, not on undefined behavior: the test
`native::tests::copyable_generic_bodies_share_their_lists_on_both_tiers`, added with
[ADR-0179](../docs/decisions/0179-a-function-type-parameter-is-copyable-unless-marked-resource.md),
compiles through Cranelift without the `cfg_attr(miri, ignore)` every other native compile test
carries, so Miri reached the JIT's `mprotect` and aborted
([failed run](artifacts/nightly-miri-4d1e997c/manifest.json), SHA-256
`d5591f18b446da16ae1b1ba2f4e4a9f7511ef9151e824b7524faabb7de733c08`). `d09325c8` adds only that
attribute. Outside Miri the attribute compiles to nothing, so the merge and nightly runs at
`4d1e997c` describe the same compiled code; Miri ran again at `d09325c8`, and its coverage gate
still reaches all 51 unsafe blocks in scope. A scan of every test added to Miri's scope since its
last pass at `514c550b` found no other test that compiles natively without the attribute.

## Evidence beside the manifests

- **LeetCode requalification.** At `adc0c92f`, on the same host: all 131 present programs pass on the
  VM, Python, Go and Rust against the independent oracle, and `evals/leetcode/qualification.json`
  qualifies 130 of 150, as before. Its run results, the rebound family contracts and the batch16
  review are at the tag `evidence-2026-11-08`; the harness tests read them from there inside the
  merge run above. Between `adc0c92f` and `d09325c8` the only changes under `crates/` are three
  test attributes (two Windows lint expectations in `crates/wizc/tests/native_agreement.rs` and
  one Miri ignore in a unit test). The harness's compiler-input digest counts those files, but the
  release `wzi` the programs ran on is built without them.
- **Windows.** At `f52d2445`, on the owner's desktop (x86_64-pc-windows-gnu): `cargo clippy
  --workspace --all-targets --locked -- -D warnings` passes, which fires the thread-local lint
  Linux cross-checking cannot; a release `wzi.exe` checks and runs a project with an import and
  refuses a directory posing as a module. No Rust source changed between `f52d2445` and `4d1e997c`.
- **Information runs** (never doors, [ADR-0176](../docs/decisions/0176-performance-numbers-are-information-not-doors.md)),
  at `4d1e997c` on the laptop: the memory comparison, five samples, Wizzy over Go, alloc_churn 0.868,
  cow_unique 2.54, cow_shared 0.454, green_fanout 1.494, deep_drop 0.241, frame_reuse 0.836,
  list_map_churn 1.032; four ported service programs at scale 10 agree with Go and Rust, the VM
  taking 4.3 to 10.2 seconds against Go's 0.017 to 0.037.

## What changed on purpose since the declaration

The pass is a restyle, but five decisions taken during it change the language or its tools, each
recorded before it landed: [ADR-0175](../docs/decisions/0175-five-cuts-give-each-job-one-spelling.md)
(one spelling per job, wrapping arithmetic in `std.num`),
[ADR-0177](../docs/decisions/0177-three-kinds-of-compiler-limit.md) (program, answer and request
limits), [ADR-0179](../docs/decisions/0179-a-function-type-parameter-is-copyable-unless-marked-resource.md),
[ADR-0180](../docs/decisions/0180-two-engines-with-separate-jobs.md) (the tree walker leaves the
CLI; the VM runs programs), [ADR-0181](../docs/decisions/0181-for-inout-leaves-the-language.md) and
[ADR-0182](../docs/decisions/0182-scope-deterministic-leaves-the-language.md). They touch only open
rows; no held M1 row is governed by a record they supersede. So the plan's equivalence check,
`git diff --stat <base>..<revision> -- '*.wzi' '*.out' '*.diagnostics' examples/site/expected`, is not
empty here: 859 files, mostly removed fixtures of the removed constructs, each change landing with
the decision that made it.

## Limitations

- One Linux host ran the merge, nightly and Miri jobs; hosted Windows and macOS jobs did not start.
- The CLI capture was last compared at `71d31cc4` (every difference attributed); it was not rerun at
  `4d1e997c`.
- The quiet-host scale gate and retention soak were not rerun; since ADR-0176 they are information.
- The memory comparison's cow_unique and green_fanout rows sit above Go on this host, as before.
