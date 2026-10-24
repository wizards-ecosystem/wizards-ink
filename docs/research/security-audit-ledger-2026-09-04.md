# Security audit ledger, 2026-09-04

This ledger preserves the disposition of the seventeen findings from the 2026-09-03
whole-tree security audit after its working file was retired. The original report was
verified against `596724f`; the commits below then closed every actionable item. This is
traceability evidence for G-080 in [ROADMAP.md](../../ROADMAP.md), not a claim that later
code is free of vulnerabilities.

`Fixed` means the reported behavior has a focused regression gate. `Recorded` means the
observation is an intentional or bounded current property rather than a vulnerability.
`Open` means the mitigation belongs to a later milestone and remains visible there.

| ID | Original finding | Disposition | Fix or governing record | Regression evidence |
| --- | --- | --- | --- | --- |
| F-01 | Exponential expansion of inferred types | Fixed | `bce2ccb`, completed at the growth point by `1be7118`; ADR-0121 | `crates/wizc/tests/check.rs` exercises binding, nested-call, argument, return, and alternate-binding shapes through `type-size-limit` |
| F-02 | `wzi test` and `wzi repl` lacked launch authority attenuation | Fixed | `274c210` routes both through the same allowance mechanism as `run` | `a_test_block_cannot_do_what_it_was_not_allowed` and `a_session_cannot_do_what_it_was_not_allowed` in `crates/wzi/tests/cli.rs` |
| F-03 | Terminal control sequences reached human diagnostics | Fixed | `fdf1cd0` visibly spells controls in paths and diagnostic text | `crates/wizc/src/diagnostics.rs` unit tests cover excerpts, paths, messages, notes, help, and caret placement |
| F-04 | Bidirectional and invisible source characters passed silently | Fixed | `a082d9a`; ADR-0124 and `docs/spec/01-lexical.md` define the refused set | lexer tests `a_hidden_character_is_refused_wherever_it_sits` and `a_raw_control_character_is_named_by_its_code_point` |
| F-05 | MCP had no workspace confinement and `format` exposed whole files | Fixed for the reported direct-path case | `274c210` added mandatory root confinement | `a_path_outside_the_root_is_refused_not_read` in `crates/wzi/tests/mcp.rs`; transitive and race resistance remain security-review surfaces |
| F-06 | Unsafe allocator and native paths lacked retained dynamic-analysis and invariant evidence | Fixed as a gate | `aef1ce7` added the Miri job, release-mode layout assertion, and local safety invariants | `.github/workflows/ci.yml` runs `wizrt` and `wizc` interpreter tests under Miri; focused heap/native unit tests remain beside the code |
| F-07 | Replayable `std.random` looked suitable for secrets | Fixed as an explicit boundary | `14ff539` documents SplitMix64 and schedules a separately named secure source | generated inventory and `docs/spec/prelude-inventory.md` say reproducible, not cryptographically secure, and forbid token/key/nonce/password use |
| F-08 | Uncatchable traps can terminate a future service | Open by design | `cebb41c`; ADR-0130 and G-090 require an explicit supervised fault domain before such a service is advertised | Gate 2 in `docs/launch/readiness.md` and FD-02 in `docs/design/interactions.md` keep the limitation and containment gate visible |
| F-09 | Personal notes were ignored only per clone | Fixed | `04ca1b4` moved `/inbox_notes/` into the tracked `.gitignore` | the tracked ignore rule is shared by every clone |
| F-10 | An inline JSON-LD block admitted a latent `</script>` close | Fixed | `990715a`; the current renderer escapes `<` as `\u003c` | the site check exercises staged pages and the layout owns the only inline JSON-LD serialization path |
| F-11 | Pinned GitHub Action revisions drifted between workflows | Fixed | `04ca1b4` reconciled pins and paired upload/download majors | current workflows use one full SHA per repeated action; Dependabot owns updates |
| F-12 | A successful fallback merge printed a decline warning | Fixed | `8553d30` limits the warning to a merge that needs action | `ordinary_nonconflicting_changes_fall_back_without_touching_the_target_in_place` in `crates/wzi/tests/merge.rs` |
| F-13 | A tiny portable artifact may emit up to the fixed 64 MiB output budget | Recorded | The host-configurable output and step limits are the intended boundary | `crates/wizrt` execution-limit tests pin `DEFAULT_MAX_OUTPUT_BYTES`, `with_max_output_bytes`, and the typed `OutputLimitExceeded` trap |
| F-14 | Interned runtime strings live for the process lifetime | Recorded | The interner accepts only a compiled program's constant table; services do not execute programs | `interned_strings_use_the_immortal_count_without_rc_traffic` pins the ownership model; a future execution service must reopen this row |
| F-15 | A stray stdout write could corrupt stdio protocols | Fixed as a structural gate | `04ca1b4` denies Clippy's stdout and stderr printing lints in `wizc` | `cargo clippy --all-targets -- -D warnings` rejects library printing; protocol frontends alone own framing |
| F-16 | A literal division by zero checks and traps only if evaluated | Recorded | Lazy module constants are intentional; the operation is a typed runtime trap, not compiler execution | `division_by_zero_traps` plus VM/native differential cases pin the runtime behavior; unused constants remain unevaluated |
| F-17 | A bare entry filename lost its local module search path | Fixed | `88eef90` treats an empty parent as the current directory | `a_bare_entry_filename_still_finds_its_imports` in `crates/wzi/tests/cli.rs` covers `main.wzi` and `./main.wzi` |

## Current boundary

This ledger closes the historical traceability gap; it does not freeze the security
assessment. In particular, F-05's original direct absolute-path exploit is fixed, while
root identity changes, transitive reloads, Windows device/UNC paths, and resource bounds
must be re-evaluated against the current compiler-service implementation. New findings
receive new identifiers rather than rewriting F-01 to F-17.

The repository-wide [2026-09-04 scan](security-scan-2026-09-04.md) now assigns those
identifiers. SEC-2026-001 (confined reload following a replaced path) and SEC-2026-002
(Windows namespace I/O before rejection) are repaired by the audited change with
capability-relative source loading. SEC-2026-003 (aggregate compiler-service resource
exhaustion) has implemented aggregate admission, request budgets and cancellation controls
under ADR-0154. Its [current disposition](security-scan-2026-09-04.md#sec-2026-003-compiler-services-retain-attacker-sized-aggregate-state)
remains `needs_review` under G-024 until the exact candidate's complete retirement,
memory-ceiling, fuzz and retained-state evidence qualifies it. The historical absence of
limits is no longer a current implementation claim.
