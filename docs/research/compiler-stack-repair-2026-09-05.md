# Compiler stack repair, 2026-09-05

This is implementation evidence for
[G-020](../../ROADMAP.md#m1-foundation-repair-and-the-final-pre-baseline-surface), not a
new nesting limit, a milestone declaration, or a separate work program. The accepted
contract is ordinary-stack compiler APIs. The oversized wrappers are removed in the
preparation tree after ordinary Windows caller checks; the cross-platform gate remains
necessary before G-020 is declared held.

## Mechanism

Source-shaped calls are replaced with explicit continuation records in heap worklists.
Entering a node schedules its children and the operations that must follow them. The
continuation retains scope, allocation, diagnostic, and emission order. No parser limit
is reduced, no stack-growing dependency is introduced, and no frontend substitutes a
different execution path.

The parser keeps its existing 256 nesting budget and lossless event stream. Type
inference keeps ADR-0121's independent type-size ceiling. Those budgets do not establish
the ordinary-stack claim for later passes; each pass needs its own implementation and
evidence.

## Component evidence

These checks ran on Windows during preparation. The first compiler checkpoint is
`a9cf638a10165aff25e41cc00692e30d01196ba9`, pushed to `prelaunch-foundation`. It passed
`cargo fmt --all`, `cargo clippy --all-targets -- -D warnings`, and the complete
`cargo test --locked` gate: 1,425 passed and three existing ignored tests. Component
checks are `tested` implementation evidence, not a formal proof or a Foundation
milestone declaration.

| Component | Repair and checks |
| --- | --- |
| [Syntax reconstruction](../../crates/wizc/src/syntax/tree.rs) | Iterator frames preserve token order, trivia, CRLF, Unicode, and recovered tokens; a 20,000-node internal arena reconstructs on an ordinary spawned thread |
| [Parser](../../crates/wizc/src/syntax/parser.rs) | One grammar scheduler covers expressions, patterns, types, statements, and interpolated strings. The 27 parser tests, 36 resilience tests, and 12 corpus tests passed; parsed trees, diagnostics, and unparsed-hole spans matched the previous parser across 1,234 existing sources |
| [Lowering](../../crates/wizc/src/lower.rs) | One scheduler covers mutually nested expressions, patterns, blocks, and string holes; types and assignment paths also use worklists. All 18 lowering tests passed; AST arenas, diagnostics, closure identities, and cut-short markers matched the previous lowerer across 1,114 existing nonfuture, nontemplate sources |
| [Formatter](../../crates/wizc/src/fmt/mod.rs) | Source consumption and document assembly retain their order through explicit continuations. Layout, token/path helpers, and structural verification are iterative. All 52 formatter unit tests and 11 formatter integration tests passed, including ordinary-thread legal nesting and canonical corpus output |
| [Effect traversal](../../crates/wizc/src/check/effect_check/walk.rs) | Continuations retain closure-local summaries, restore enclosing scopes, and sequence arguments, defaults, calls, and cleanup. The effect, determinism, and capability suites passed; focused tests cover 20,000 nested closure/block layers and binding a closure before its later call |
| [Effect namespaces](../../crates/wizc/src/check/effects.rs) | Namespace interning and visibility use worklists; canonicalization is two forest passes. All ten unit tests passed, including deep namespaces and exhaustive subset comparison against declared-effect coverage for a mixed nominal forest |
| [Linearity](../../crates/wizc/src/check/linear.rs) | One continuation engine preserves value scopes, branch joins, loop contexts, delayed argument consumption, and cleanup. Diagnostics, drops, unwind plans, temporaries and body layouts matched 178 fixtures; two ordinary-thread depth tests and 135 integration tests passed |
| [Determinism](../../crates/wizc/src/check/determinism.rs) | Expressions, calls, callbacks, cleanup bodies and nested scopes share a continuation driver. Structural projections and callable clone/drop use worklists. Ordered diagnostics and all 30 scope fact records matched 178 fixtures; three ordinary-thread depth tests and 131 integration tests passed |
| [Type operations](../../crates/wizc/src/check/types.rs) | Cloning, equality, rebuilding, instantiation, resolution, display, size, occurs checks and unification use worklists. Fourteen unit tests passed, including two 8,192-layer tests on a 128 KiB thread stack. Caller-owned boxed type destruction and derived debug output remain separate acceptance concerns |
| [Inference traversal](../../crates/wizc/src/check/infer/walk.rs) | Expressions, blocks, closures, control flow, collections, matches, fields and places use continuations. Full inference tables and diagnostics matched 1,125 sources. Three ordinary-thread tests cover 20,000 expression/control layers, 8,192 closures, and deep recovery/access paths. Calls, candidate probes and pattern binding remain in the next slice |
| [Escape analysis](../../crates/wizc/src/check/escape.rs) | Work items carry the closure/task boundary and preserve source binding order; pattern binding is iterative. Two 20,000-layer ordinary-thread tests preserve direct-call and shadowing rules; checker and effect integration suites passed |
| [Query helpers](../../crates/wizc/src/api.rs) | Place mutability follows the base iteratively, projection typing unwinds a path, and hole-shape matching uses borrowed type pairs. Query and hole suites passed, with deep reference discovery and wildcard-shape tests |
| [VM patterns](../../crates/wizc/src/vm/compile/patterns.rs) | Matching, binding, and wildcard initialization use worklists; alternative failures and successful jumps retain their patching order. The 102 VM tests plus the resource and corpus suites passed |
| [VM compilation](../../crates/wizc/src/vm/compile.rs) | A unified continuation engine covers expressions, calls, places, statements, loops, scopes and matches. Every body and metadata pool matched 575 valid standalone programs. Five compiler units, 102 VM tests, six differential tests, 75 resource tests and 12 corpus tests passed; two existing differential tests remained ignored |
| [VM borrowed-slot reads](../../crates/wizc/src/vm/exec.rs) | Scalar, value and cloning reads reuse iterative slot resolution. A 20,000-slot ordinary-thread test also checks that entry cleanup consumes owned cells and preserves borrowed storage |

The next checkpoint, `4c6a2140964c5502f8a63ffa424dbc64fd76a3cd`, adds the following
repairs and reconciles the five accepted upstream dependency/workflow updates. Its
[retained gate](artifacts/compiler-stack-4c6a214/gate.json) records 1,454 passing Rust
tests, three existing ignored tests, default/profiling Clippy, Rust 1.95, ordinary
caller measurements and packaged CLI example verification. It is pushed to the
preparation branch and reviewed through [draft PR 10](https://github.com/wizards-ecosystem/wizards-ink/pull/10).

The same clean revision also passes the [remaining local gates](artifacts/compiler-local-gates-4c6a214/summary.json):
WebAssembly compiler Clippy, bare-target runtime checking, default-feature Rust 1.95
checking, and a fresh dependency audit. The audit records 139 dependencies, zero reported
vulnerabilities or warnings, and no ignored advisories against RustSec database revision
`5a0ebedfe8bdd2e295b171f4162f8c977bcad9a5`. Exact commands, logs, tool versions and source
stability checks are retained. These are Windows GNU host results.

| Component | Repair and checks |
| --- | --- |
| [Native preparation](../../crates/wizc/src/native/preparation.rs) | Four dependency proofs use worklists while preserving their distinct cycle results and predecessor joins. All 2,863 proof points across eight fixtures match the previous implementation. Two new ordinary-thread dependency tests, 45 native units and 102 VM tests passed |
| [Type debug formatting](../../crates/wizc/src/check/types/debug.rs) | Debug rendering uses continuations. Every variant matches Rust's derived text across twelve format modes and nested external debug builders; ordinary threads render 8,192 compact and 2,048 pretty layers, followed by implicit destruction |
| [Shared signatures](../../crates/wizc/src/check/world/type_lowering.rs) | Type lowering and private-type discovery use worklists and retain diagnostic order. Overload overlap uses finite bindings with an occurs check, without the previous 64-level fallback. Deep ordinary-thread walks and diagnostic-order tests pass; an independent multivariable ground-instance oracle compares 331,776 ordered signature pairs. All 195 checker, import, overload and trait integrations pass |
| [Exhaustiveness](../../crates/wizc/src/check/exhaust/patterns.rs) | Pattern normalization, clone/drop, recovery marking and shared sequence-tail destruction use worklists. Four units cover 20,000 pattern layers, 30,000 shared tails, arity recovery and a legal 220-level source match; checker, corpus and exhaustiveness integrations passed |
| [Inhabitation](../../crates/wizc/src/check/inhabited.rs) | Type evaluation uses continuations with the same left-to-right formula folds and 32-clause widening rule. Two units cover 20,000 mixed nominal/tuple layers and boundary substitution; all eighteen inhabitation integrations passed |
| [Type destruction](../../crates/wizc/src/check/types/drop.rs) | Implicit `Drop` detaches owned children into a worklist, preserving the public variants. Consuming compiler paths take fields through mutable ownership without added subtree clones. Three ordinary-thread tests cover 100,000 mixed layers, wide trees, `World`/`ModuleTables` owners and unwind. The isolated repair `11a7c1f` passed the complete Rust gate and has been reconciled into the preparation tree |
| [Inference completion](../../crates/wizc/src/check/infer/walk.rs) | Calls, constructors, UFCS, methods, contextual retries, candidate probes and patterns now use continuations. All 1,125 original module-table snapshots remain identical. The 82 selected checker tests and 121 overload, hole, trait and in-place integrations pass; deep tests cover 12,000 mixed calls, 16,384 constructors, 20,000 patterns and 8,192 suspended candidate scopes |
| [REPL preprocessing and execution](../../crates/wizc/src/repl.rs) | Return discovery uses the shared AST child inventory and respects separate closure/task bodies, including previously missed conditions, arguments, assertions and interpolation. Resumed execution shares the VM scheduler loop so a child's return cannot finish the persistent main frame. All 38 REPL tests pass, including a 20,000-layer walk, task returns, rollback and continued execution; 31 concurrency and 102 VM integrations also pass |
| [Ordinary callers](../../crates/wizc/tests/ordinary_stack.rs) | Five complete compiler cases and fifteen actual LSP/MCP/query-service cases pass on default spawned and executable main threads, in debug and release. Fourteen files lose their oversized wrappers; explicit default test threads retain panic classification and runtime-counter isolation. The 265 affected compiler integrations and two CLI dispatch tests pass |

Local parity snapshots are under `target/`: `lowering-before.txt` and
`lowering-after.txt`, `linear-before.json` and `linear-after.json`,
`determinism-before.json` and `determinism-captures.json`, `inference-before.txt` and
`inference-after.txt`, and `bytecode-before.txt` and `bytecode-after.txt`. They describe
the preparation run, not a released compiler. Permanent behavior tests remain in the
repository; temporary snapshot generators are removed after comparison.

## Measurement and remaining acceptance

G-020 remains open until the complete repository and platform gates hold at a candidate
revision. Worklists do not imply that every dependency is iterative. The parser nesting budget
and inferred type-size ceiling are not universal bounds on public `Ty`, signatures, or
temporary instantiated types. The implicit destruction repair is therefore tested through
ordinary scope exit and unwind; earlier manual root dismantling has been removed from
the deep API, trait, world, inhabitation and debug tests.

The public `on_big_stack` function, CLI wrapper and oversized integration helpers are
removed. The CLI dispatches directly from `main`; tests needing panic capture or fresh
thread-local counters explicitly spawn an ordinary thread. The remaining 128 KiB,
512 KiB and 1 MiB stack settings are small-stack regression tests, not production helpers.

The nondefault `stack-profile` feature samples a non-inlined helper's local marker
address relative to a same-thread baseline. Its metric is
`max_observed_frame_address_displacement_bytes`. Calibration, named sites, nested
measurement cleanup and thread isolation are recorded. This safe Rust measurement
includes instrumentation and compiler layout effects, and misses unsampled transient
peaks and uninstrumented dependencies. It is not a stack pointer, high-water mark or
upper bound. `black_box` and inlining attributes are best-effort compiler hints
([Rust documentation](https://doc.rust-lang.org/std/hint/fn.black_box.html),
[code generation attributes](https://doc.rust-lang.org/reference/attributes/codegen.html)).

The [measurement runner](../../scripts/stack_profile.py) preserves compiler-input
manifests, executable hashes, before/after stability checks, command logs and raw reports.
The [Windows checkpoint run](artifacts/compiler-stack-4c6a214/profile/execution.json)
at clean `4c6a214` produced four stable build attestations and observed maxima of
57,792 bytes in debug and 22,256 in release. These are instrumented observations at
one revision on one platform. CI is configured to run the same checks on Linux,
Windows and macOS and upload their artifacts. The first
[matrix attempt](https://github.com/wizards-ecosystem/wizards-ink/actions/runs/33957061651)
was refused at GitHub's account billing/spending preflight; every job had zero executed
steps. It establishes no platform result. The
[foundation preparation record](foundation-preparation-2026-09-04.md) owns that final
validation record and the broader completion boundary.

## Declaration, 2026-09-06

G-020 was declared held on 2026-09-06 on the local Windows GNU and Linux gates of the
[declaration record](milestone-declarations-2026-09-06.md); the hosted matrix stays the
recorded limitation, and the sentences above that call G-020 open describe the state at
their own dates. The `stack-profile` runner did not compile between `32557e8` and
`07218f6`, which is after every measurement above was taken.
