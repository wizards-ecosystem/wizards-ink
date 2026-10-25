<!-- WZAUDIT: current finding dispositions; historical observations stay source-bound. -->

# Findings index

The index keeps all fifteen finding IDs and their current dispositions. Resolved issues
link to the rule and regression that now own the behavior; open records own the remaining
work. An integrated repair does not declare its roadmap row qualified or held. The
[integration record](../../docs/research/audit-suite-integration-2026-09-05.md) maps the
acceptance work to the existing roadmap.

Reported issues describe their original observations. The [report](REPORT.md#latest-source-bound-run-at-0f3049a)
keeps the probe outcomes at `0f3049a`, separate from later repairs. WZA-008 and WZA-009
also retain their original-workload verification at 120 seconds and the
[counter rerun](results/text-bench-0f3049a.md). Those measurements are evidence at their
recorded sources, not a run of the current candidate.

| ID | Severity | Kind | Reported issue | Found by | Current disposition and evidence |
| --- | --- | --- | --- | --- | --- |
| [WZA-001](findings/WZA-001-vm-internal-panic-at-depth-limit.md) | P0 | defect | VM aborts with internal `unreachable` when the depth limit is hit while frames hold heap values; tree walker panics cleanly | `probes/vm_depth_limit_*.wzi` | repair integrated (`a9cf638`, `583a4a2`); broader execution-budget qualification remains open under G-027 |
| [WZA-002](findings/WZA-002-call-depth-limit-blocks-recursive-solutions.md) | P1 | limitation | Fixed 4,000-frame call-depth limit rules out recursive solutions on LeetCode-sized inputs | `probes/vm_depth_limit_plain.wzi` | dissolved (`583a4a2`; G-027) |
| [WZA-003](../../docs/spec/05-functions.md#inout-parameters) | P2 | limitation | Self-reading ordinary arguments to an `inout` call were rejected | `probes/diag_inout_self_read.wzi` | two-phase evaluation integrated in `4648fd94`; [checker controls](../../crates/wizc/tests/check.rs) and [backend agreement](../../crates/wizc/tests/vm.rs) cover it; G-040 qualification and declaration remain open |
| [WZA-004](findings/WZA-004-let-bound-closure-cannot-mutate-captures.md) | P2 | gap | A `let`-bound closure that is only called is treated as escaping, so local helpers cannot mutate captured state | `probes/diag_let_bound_closure.wzi` | conservative capture behavior remains; its predictability question moved with the reader study to G-136 ([ADR-0166](../../docs/decisions/0166-the-reader-study-gates-the-public-preview.md)) |
| [WZA-005](findings/WZA-005-lone-brace-in-string-cascades.md) | P2 | diagnostic | A lone `{` in a string cascades into four errors, and in match-arm position produces no `unparsed-hole` at all | `probes/diag_lone_brace*.wzi`, historical `SYNTAX_STYLE.wzi` | repaired; [resilience tests](../../crates/wizc/tests/resilience.rs) cover both repros; G-023 and G-024 qualification remains open |
| [WZA-006](findings/WZA-006-nested-fn-cascade-leaks-error-type.md) | P2 | diagnostic | Nested `fn` yields six diagnostics, leaks the `{error}` type, and never says nested functions do not exist | `probes/diag_nested_fn.wzi` | repaired; [resilience tests](../../crates/wizc/tests/resilience.rs) cover the repro; G-023 and G-024 qualification remains open |
| [WZA-007](findings/WZA-007-syntax-style-file-does-not-compile.md) | P2 | docs | Root `SYNTAX_STYLE.wzi` LeetCode showcase does not check (four stale spellings) | Historical `SYNTAX_STYLE.wzi` | dissolved (`0bdc012`; G-008, G-110) |
| [WZA-008](findings/WZA-008-generic-copy-cleanup-cost.md) | P1 | performance | Generic Copy values trigger quadratic resource-cleanup scans | Retained Min Stack counter controls | dissolved (`1c23e98`; G-028, G-056) |
| [WZA-009](findings/WZA-009-place-validation-cow-cost.md) | P1 | performance | Tree place-validation temporary forces a clone for each unique-list pop | Retained fill-only and fill/drain controls | dissolved (`1c23e98`; G-028, G-056) |
| [WZA-010](findings/WZA-010-indexed-place-push-copies-inner-list.md) | P1 | performance | A push through an indexed or keyed place copies the inner collection every time | `probes/perf_nested_place_push.wzi`, LC210 | repaired; [ownership tests](../../crates/wizc/tests/memory/ownership.rs) cover aliases, panic and cancellation; original-density LC210 qualification remains open |
| [WZA-011](findings/WZA-011-unbounded-generic-list-argument-cost.md) | P1 | performance | A List argument to an unbounded generic parameter costs O(n) per call, so `xs.slice(r)` is not O(1) | `probes/perf_unbounded_generic_argument.wzi`, LC271 | repaired except requirement calls, cleanup's `close` and declined functions, which keep the general plan (open conflict with spec/03); the [Copy plan tests](../../crates/wizc/src/check/copy_variants/tests.rs) count direct calls, closures and conversions as copy-free and linear on the VM, tree walker and native tier and spawned tasks on the VM and native tier (the tree walker refuses `spawn`), and the [resource tests](../../crates/wizc/tests/resources.rs) close resource lists once on every exit, defaults included |
| [WZA-012](../../docs/design/tooling.md#design-rules-for-all-tooling) | P1 | tooling | `wzi run`, `build` and `test` printed compiler warnings on stdout | every comparison driver | repair integrated in `62141411`; [CLI stream regression](../../crates/wzi/tests/cli.rs) covers run, tree walk, test and check |
| [WZA-013](findings/WZA-013-builtin-call-overhead-in-tight-loops.md) | P2 | performance | A builtin call such as `max(a, b)` costs several times the comparison it replaces | `probes/perf_call_and_concat_costs.wzi`, LC312 | open |
| [WZA-014](findings/WZA-014-tree-walk-concat-reassignment-is-quadratic.md) | P2 | performance | `out = out.concat(part)` is linear on the VM and quadratic on the tree walker | `probes/perf_call_and_concat_costs.wzi` | repaired; [interpreter controls](../../crates/wizc/src/interp/eval/tests.rs) count no copy for a unique builder; no quiet timing taken |
| [WZA-015](findings/WZA-015-remaining-library-gaps.md) | P3 | gap | Library gaps the 2026-10-22 programs still meet (descending ranges, open-ended slices, `pow`, List `remove(i)`, `Set.to_list`) | the 54 refreshed comparison programs | open; `any` landed under ADR-0165 and `&=` is refused with a targeted diagnostic under G-055 |
