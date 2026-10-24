# Crucible identity map, 2026-10-24

This record maps every choice in the [identity register](../vision.md#identity-register)
to the real programs of G-110's M1 stage that press on it, the tests that run them, and
the gaps. [G-110](../../ROADMAP.md#m1-foundation-repair-and-the-final-pre-baseline-surface)
accepts when "every identity claim has at least one real program pressing on it; toy
snippets supplement, never replace." Its M1 stage covers three of the four permanent
crucibles: the algorithm corpus, the compiler rehearsal and the executable backend
artifact program. The package and interop application is M2-S5 and production
self-hosting is M4 (ROADMAP `Later stages of M1 obligations`), so neither is an M1
obligation here. The map is taken at `main` `50183a7a` plus the byte path, the codec
interface and the upload handoff added to the artifact program the same day. It declares
no row held.

## The three M1 crucibles

| Crucible | Programs | Tests that run them |
| --- | --- | --- |
| Algorithm corpus | [`evals/leetcode/problems/`](../../evals/leetcode/problems/) (131 problem files of the 150-entry catalogue) and the Wizzy drivers under [`evals/leetcode/comparisons/`](../../evals/leetcode/comparisons/); [`qualification.json`](../../evals/leetcode/qualification.json) binds 130 qualified solutions with size, readability, allocation and diagnostic evidence | `crates/wizc/tests/leetcode.rs`: `every_qualified_solution_is_present_at_its_recorded_bytes` and `every_qualified_solution_checks_clean_and_answers_its_recorded_example` (canonical format, a clean check, and the pinned answer on the tree walker and the VM) |
| Compiler rehearsal | [`generated/selfhost/`](../../generated/selfhost/): lexer, parser, checker, evaluator and constant folder for a small language, 2,473 lines in ten source modules and one test module | `crates/wizc/tests/selfhost.rs`: `the_rehearsal_checks_clean`, `the_rehearsal_is_canonical`, `the_folding_transformation_runs_on_both_backends`, and the ignored `the_rehearsal_passes_its_own_tests_on_both_backends` (soak only); `crates/wizc/tests/holes.rs` and `crates/wizc/src/api/projection/context/tests.rs` query a truncated rehearsal module; `crates/wizc/tests/native_agreement.rs` loads the rehearsal into its native corpus |
| Backend artifact program | [`evals/backend-artifact-store/main.wzi`](../../evals/backend-artifact-store/main.wzi) with its [README](../../evals/backend-artifact-store/README.md) and the incorrect control guest under `crates/wizc/tests/fixtures/embedded/programs/backend_artifact_store/` | `crates/wizc/tests/backend_artifact_store.rs` (eight application tests: the six-scenario fault matrix, the wrong-program control, panic and live-lease cancellation, the upload handoff under cancellation and in flight, depth refusals, bounded reports, typed output failure, the two-fault control) against the independent model in `crates/wizc/tests/backend_artifact_store/` |

The [artifact-store record](backend-artifact-store-2026-10-11.md) and the
[algorithm qualification](../../evals/leetcode/qualification.json) own the evidence
behind each program; [generated/README.md](../../generated/README.md) owns the
rehearsal's history.

## Each register row and the programs that press on it

Counts of feature use below are of the Wizzy sources named above, taken by searching
them on this date. A program "presses" on a claim when the claim's failure would make
that program fail to check, run or answer as recorded.

| Choice | Class | Real programs that press on it | Gap or later stage |
| --- | --- | --- | --- |
| colorless suspension | identity | The artifact program: `build` spawns two dependency tasks in a `scope`, joins them and receives their completions with no async marking on any signature; its cancellation scenario parks a task on a channel receive and cancels it through a failing sibling (`panic_and_live_lease_cancellation_preserve_attempts_and_committed_release`) | Neither the algorithm corpus nor the rehearsal spawns a task. No test asks the tooling for the artifact program's suspension facts; whether its suspension cost is visible is pressed only by `runtime_observations.rs` fixtures |
| value semantics | identity | All three. 30 algorithm sources use `inout`, and the qualification records allocation counts beside each answer; four rehearsal modules mutate through `inout`, and the folder rewrites declarations with a struct update; the artifact program copies request records into tasks and through channels | None at M1 |
| ordinary-heap acyclicity | identity | The algorithm corpus's lists-and-tries, trees and graphs comparison families (12, 11 and 11 contracts) represent linked lists, tries, trees and graphs as acyclic values or indices; the rehearsal's syntax trees are enum values | The owned graph domain and its typed handles are G-096 at M6; no M1 program holds identity-rich structure in one |
| progressive self-hosting | identity | The rehearsal checks clean, is canonical, and runs its folding tests on the tree walker and the VM | Its whole test suite on both backends runs only in the nightly soak, and no retained soak result binds the candidate. The A to B to C fixed point is M4 |
| dual FFI | identity | None | M2-S5: the package and interop crucible with a native C-ABI library and a Wasm component (G-077, G-078) |
| authority defaults | baseline contract | The artifact program declares its authority per function (`prepare` narrows to `uses fs.read, io`) and its README run grants `--allow fs --allow io`; every algorithm driver runs under an unflagged launch | Open-versus-sealed builds are pressed only by `authority.rs` and the CLI tests; no crucible builds sealed |
| panic supervision | baseline contract | The never-resume half: the artifact program's panic scenarios end the scope, run every lease cleanup once and keep an earlier committed release (`panic_and_live_lease_cancellation_preserve_attempts_and_committed_release`) | Supervisor policies are G-090, delivered after M1 |
| interface conformance | baseline contract | The artifact program: its `Codec` interface has two explicit conformances, `LineCodec` and `FrameCodec`; `build` selects one from each request's format and `open_upload<C: Codec>` encodes the artifact through the bound. The Cold, Warm and Mixed scenarios write or read artifacts in both formats under the fault matrix (`finite_workloads_qualify_every_baseline_occurrence_and_fresh_persistence`), so a conformance or dispatch failure changes a checked file map. The eight interface crucible programs under `crates/wizc/tests/fixtures/embedded/programs/interfaces/`, [`examples/v0.3/interfaces.wzi`](../../examples/v0.3/interfaces.wzi) and the predictability snippet `s11_mirrors` supplement it | The artifact program presses one interface without a type parameter, an authority ceiling or a cross-package conformance; those stay with the dedicated crucibles. Its interface path runs on the VM only, because the test runs the program on the VM |
| concurrency hierarchy | identity | The artifact program's tasks, values, channels and its upload moved between tasks | Actors are G-094 |
| staged stability | baseline contract | The algorithm solutions are pinned to recorded bytes and the rehearsal to canonical form, so a language change that breaks either fails ordinary tests | No project is pinned at a declared language level yet, which is the evidence that would reopen the row |
| evidence vocabulary | identity | Not a program claim. Each crucible's record states its results in the six classes, and the documentation tests check that a guarantee names one | None |
| owned graph domains | deferred | None | M6 (G-096) |
| transfer | baseline contract | The artifact program: each request moves an `Upload` resource over a rendezvous channel to the store's single writer task, which performs every artifact and release write and closes the upload once before returning the outcome. The fault matrix checks the upload is opened once and closed once in every case; `an_upload_moved_to_a_cancelled_writer_or_left_in_flight_closes_once` moves an upload into a task as a spawn argument and cancels it, and leaves one buffered in a channel when its owner panics. [`examples/v0.3/pipeline.wzi`](../../examples/v0.3/pipeline.wzi) and the handoff fixtures in `crates/wizc/tests/concurrency.rs` supplement it | The upload holds data and bytes only; capabilities, native resources and actor mailboxes crossing tasks are not pressed by any crucible. The path runs on the VM only: the tree walker refuses concurrent programs |
| systems numerics and bytes | baseline contract | 19 algorithm sources use a fixed-width type or a shift (8 name a fixed-width type): 14 problem files and the comparison drivers for reverse integer, reverse bits, number of one bits, sum of two integers and counting bits; the artifact program stores, reads back and compares each artifact as `Bytes` through `fs.write_bytes` and `fs.read_bytes`, with a fault injected at every byte operation of its baseline | The artifact program's bytes are UTF-8 text, so binary formats, endian access and invalid UTF-8 are pressed only by `bytes.rs` and `examples/v0.3/archive.wzi`; no algorithm source uses `Bytes` |
| queryable compiler | identity | The rehearsal: `a_truncated_rehearsal_module_has_a_witness_that_checks_with_its_project` and `prefix_queries_leave_the_rehearsal_project_as_a_checker_that_never_asked` in `holes.rs`, and the context projection test on the truncated rehearsal module; `crates/wizc/examples/scale_bench.rs` measures query latency on its `selfhost` shape | None at M1 |
| one mechanism per job | identity | Judged against the corpora: the algorithm qualification records readability beside equivalent Go, Rust and Python programs, and the rehearsal's modernization removed 45 lines of checked-arithmetic helpers once the checked integer operations covered them | No test decides it; the evidence is the corpus judgment the row names |
| owner-led evolution | identity | Not a program claim | Reopens at 1.0 under [GOVERNANCE.md](../../GOVERNANCE.md) |

## What the map establishes

Every `identity` choice that is a claim about programs has at least one M1 crucible
program pressing on it, except dual FFI, which waits for M2-S5, and the parts of
ordinary-heap acyclicity and progressive self-hosting that wait for M6 and M4. Interface
conformance and transfer, the two baseline contracts this map first found with no
permanent crucible program, are now pressed by the artifact program's codec interface
and upload handoff; the dedicated application-shaped tests and corpus examples remain
their supplements, as G-110's acceptance requires.

The 2026-10-24 byte path in the artifact program is `tested` by
`cargo test --locked -p wizc --test backend_artifact_store`, which passed all 17 tests
on Windows; the [artifact-store record](backend-artifact-store-2026-10-11.md#2026-10-24-artifacts-move-to-bytes)
holds its evidence and limits.

The codec interface and upload handoff are `tested` by the same command, which passed all
19 tests on Windows; the
[artifact-store record](backend-artifact-store-2026-10-11.md#2026-10-24-a-codec-interface-and-an-upload-moved-to-a-writer-task)
holds their evidence, case counts and limits.
