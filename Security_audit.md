# Security audit: Wizards Ink / Wizzy

**Date:** 2026-09-03
**Tree:** `main`, audited from `3577303` through `596724f`, which is the state every finding below
was last verified against. Other sessions were committing throughout, so findings were re-verified
against release binaries built from the tree as it moved, and a final pass at `596724f` re-confirmed
the status of all seventeen. Two were acted on during the audit: F-10 is resolved in `990715a`, and
F-01 is fixed in `bce2ccb` then `1be7118` (the first attempt was verified, bypassed by a smaller
input, and re-fixed; all three states verified independently).
**Scope:** the whole repository. `crates/wizc`, `crates/wzi`, `crates/wizrt`, `crates/wizrun`,
`site/`, `.github/workflows/`, `scripts/`, dependency graph, and the language's own authority model.
**Method:** source review, targeted exploitation, differential testing, Miri, and fuzzing
(8,200 generated cases across five entry points). Everything claimed here was reproduced against a
built binary; nothing is inferred from reading alone.

This audit is adversarial by construction. It is organised as findings first, then the list of
things that were attacked hard and held, because the second list is longer than the first and a
reader who stops after the findings would come away with the wrong impression of this codebase.

---

## 0. Threat model

A language toolchain has five distinct trust boundaries. They are treated separately throughout.

| # | Boundary | Attacker input | Who is exposed |
|---|---|---|---|
| T1 | Compiling untrusted source | a `.wzi` file | anyone running `wzi check` on a cloned repo, CI, a future playground |
| T2 | Executing untrusted source | a `.wzi` file | `wzi run`, `wzi test` on a cloned repo or a PR |
| T3 | Executing untrusted bytecode | a `.wzb` artifact | `wizrun`, any embedder of `wizrt` |
| T4 | Long-lived servers | JSON-RPC frames plus filesystem paths | `wzi lsp`, `wzi mcp`, `wzi serve` |
| T5 | Supply chain | a pull request, a dependency | maintainers, release consumers |

The project's own position is stated accurately in `STATUS.md` and
`docs/research/capability-runtime-handoff-2026-09-02.md`: the launch allow-list "is not an OS
boundary and cannot become one by adding flags," and OS sandboxing is v0.3. Nothing below disputes
that. The findings are about gaps *inside* the model the project already claims, plus the ordinary
implementation surface that any compiler has.

---

## 1. Findings, ranked

### F-01 (High) Exponential type-inference blowup. FIXED during this audit, on the second attempt

**Boundary:** T1, and therefore T2, T4, and CI.
**Component:** `crates/wizc/src/check/types.rs`

`Ty` (`check/types.rs:20`) is a fully expanded owned tree: `Box<Ty>`, `Vec<Ty>`, no interning, no
hash-consing, no structural sharing. `Unifier::shallow` (`:146`) clones a bound type on every
lookup, and `resolve` (`:158`), `known` (`:214`), `is_resolved`, `mark` and `occurs` (`:314`) each
walk that tree with no memoisation. `probe` (`:330`) goes further and deep-clones the entire
`bindings` vector per call.

The consequence is that a type whose *size* doubles per source line is materialised in full. Each
`let v_i = (v_{i-1}, v_{i-1})` binds a variable to a tuple holding two copies of the previous
already-expanded type, so type size is `2^n` for `n` lines.

Reproduction:

```bash
n=22
{ echo 'fn main() {'; echo '  let v0 = 1'
  for i in $(seq 1 $n); do echo "  let v$i = (v$((i-1)), v$((i-1)))"; done
  echo "  let _ = v$n"; echo '}'; } > blowup.wzi
wzi check blowup.wzi
```

Measured, release build, one machine, `wzi check` only:

| `n` | lines of source | file size | wall time |
|---|---|---|---|
| 10 | 14 | 242 B | 0.06 s |
| 14 | 18 | 334 B | 0.26 s |
| 16 | 20 | 380 B | 1.05 s |
| 18 | 22 | 426 B | 4.6 s |
| 20 | 24 | 472 B | 21.1 s |
| 22 | 26 | 518 B | 92.0 s |
| 24 | 28 | 564 B | did not finish in 100 s |

Growth is a clean 4.4x to 4.6x per added line. On the debug build the same 518-byte file reached
**8.3 GB resident in 33 seconds** and then died with no diagnostic, no panic message, and exit code
127. That is the important part: the failure mode is a silent process death under memory pressure,
not a bounded refusal, and 8.3 GB is enough to disturb everything else on the machine.

A cheaper quadratic variant exists with linear-size types: `let v_i = [v_{i-1}]` repeated makes
total type size `O(n^2)`. A 108 KB source file takes 14.4 s; a 458 KB file exceeds 60 s.

`wzi fmt` on the same input finishes in 54 ms, which localises the cost to the checker rather than
the parser.

**Why this matters more than an ordinary slow path.** The parser already carries a correct,
comprehensive nesting bound (`MAX_NESTING = 256`, `syntax/parser.rs:89`, applied to blocks,
expressions, patterns, types and `if` chains). The checker has no equivalent. So the toolchain
refuses a deeply *written* program and accepts a deeply *inferred* one, and every consumer inherits
that: `wzi check`, `run`, `test`, `build`, the LSP (an editor opening a file hangs the server), the
MCP server (an agent-supplied buffer hangs it), and CI.

**Recommendation.** Two options, not mutually exclusive:

1. Bound inferred type size. Charge a node budget *during construction*, and emit a diagnostic in
   the same family as `nesting-limit` when it is exhausted. See the update below for why
   "during construction" is the load-bearing part of that sentence.
2. Make `Ty` a DAG. Intern types behind an index (`TyId`) or wrap subterms in `Rc`, keep union-find
   bindings, and expand only in `display`. This removes the class rather than capping it, and it
   also fixes `probe`'s per-call clone of the whole binding table.

---
#### Update: fixed in `bce2ccb` and `1be7118` (ADR-0121), after one bypassed attempt

This finding was fixed twice during the audit. The sequence is recorded because it is the most
instructive thing in this document.

**First attempt, `bce2ccb`.** `MAX_TYPE_NODES = 512` (`check/types.rs:86`), enforced by
`bounded_binding_type` (`check/infer.rs:6034`) on `let` and `var` statements, refusing an over-large
binding type as `type-size-limit`. This genuinely fixed the reported shape: `n=22` went from 92 s to
442 ms, `n=40` answered in 62 ms, and `size_exceeds` (`types.rs:259`) is properly budgeted so the
check itself is cheap.

**It was bypassed in about ten minutes, by a smaller input.** The bound tested the type
`infer_expr` had already finished building, so the cost was paid before the check ran, and it had
exactly one call site so argument and return position were not covered at all. Moving the doubling
off the binding restored the original behaviour:

```wzi
fn pair<T>(x: T) -> (T, T) {
  return (x, x)
}

fn main() {
  let _ = pair(pair(pair(...pair(1)...)))
}
```

Against `bce2ccb`: 194 B took 1.0 s, 218 B took 17.0 s, 230 B took 105 s, and 242 B spent about 40 s
of CPU before allocating 807 MB and then 4.6 GB eight seconds later, still climbing when killed.
That is the original failure mode at less than half the original file size. The same shape in
argument position (`sink(pair(...))`) and in return position hung past 60 s emitting no diagnostic
at all.

**Second attempt, `1be7118`, holds.** The ceiling is now charged at **a call's result** as well as
at a binding, which is where the growth actually happens: `pair` mentions `T` twice in its return
type, so the result is twice what it was handed, from five more characters of source. Charging there
covers argument and return position without needing its own call site for each.

Verified independently against a release build of `1be7118`, best of three runs with nothing else
on the machine:

| `n` | file size | before | after |
|---|---|---|---|
| 24 | 218 B | 17.0 s | 45 ms |
| 40 | 314 B | astronomical | 46 ms |
| 60 | 434 B | astronomical | 45 ms |
| 100 | 674 B | astronomical | 48 ms |
| 200 | 1,274 B | astronomical | 48 ms |

Flat, and independent of nesting depth, which is the signature of a budget that fires during
construction rather than after it. Argument position and return position are now diagnosed in 47 ms
and 48 ms. The diagnostic cascade is also fixed: it reports once per body rather than once per
crossing, following the parser's `reported_too_deep` precedent.

#### Whether the two charge points are exhaustive

The fix rests on an argument, stated in ADR-0121: every expression's type is at most a constant
larger than its parts', so its size is bounded by the source that writes it, and only two constructs
beat that. A name, which lets one type be used twice from a constant-length line, and a call, which
can mention a type parameter twice in a return type. I attacked that argument and could not break
it. What I tried:

- **Polymorphic recursion**, `fn grow<T>(x: T, n: Int) -> Int { return grow((x, x), n - 1) }`:
  constant source, type doubling per recursion depth. Refused in 51 ms, and doubly so. The linearity
  checker treats a generic value as potentially linear, so `(x, x)` is `use-after-move`; and rank-1
  inference would reject `T = (T, T)` on the occurs check regardless.
- **Field access on a generic struct whose field type repeats the parameter**,
  `struct Dbl<T> { p: (T, T) }` then `w.p`. This *is* a doubling site that is neither a call nor a
  binding: `w` has size `1 + |A|` and `w.p` has size `1 + 2|A|`. It cannot compound, because struct
  and enum types are nominal in this representation (`Ty::Struct(id, args)`), so a type never grows
  by traversing a definition. One access doubles once; chaining requires constructing another
  `Dbl`, which is a call and is charged.
- **Closure literals**, whose inferred type mentions the parameter in both the parameter list and
  the return. Composing them requires application, which is a call.
- **Map and list literals nested in one expression.** Source-proportional by construction: writing
  `n` levels of `{e: e}` costs `2^n` characters. Confirmed empirically, 16 levels is 328 KB of
  source.
- **Other binding forms**, `match` arm patterns and `for` loop patterns, in case only `let` and
  `var` were charged. All caught in about 55 ms, because the call-result charge fires upstream of
  whatever consumes the value.
- **Overload probing as a separate resource.** `probe` (`types.rs:330`) clones the whole `bindings`
  vector per call, so many type variables times many candidate resolutions could be superlinear in a
  way type size does not capture. Measured linear: 35 KB of source with 1,600 bindings and 1,600
  calls checks in 82 ms.

The reason the argument holds is worth stating, because it is a property of the design rather than
of the patch. Type expansion in this representation has exactly two sources: tuples expand
structurally, and generic instantiation substitutes. Nominal struct and enum types mean a type never
expands by traversing a definition. So the only ways to turn one written occurrence into two type
occurrences are a name and a call, and the two charge points match the two expansion mechanisms.
That is not a coincidence, and it is why I think the argument is sound rather than merely unbroken.

The residual is unchanged and remains recorded in ADR-0121: a deep-but-linear type
(`let v_i = [v_{i-1}]`) still costs real time, though the ceiling improved it from quadratic to
linear in file size with a large constant. Verified on `1be7118`: 19.8 KB in 261 ms, 108 KB in
1.21 s, 458 KB in 6.2 s. `Ty` interning (option 2 above) is what makes that cheap, and ADR-0121
names it as the next move without claiming it for the freeze.

**Status: fixed.** Option 2 remains worth doing for the residual, not for this finding.

### F-02 (Medium-High) `wzi test` and `wzi repl` have no authority attenuation

**Boundary:** T2 and T5.
**Component:** `crates/wzi/src/main.rs:152` (`Test`), `:236` (`Repl`); `crates/wizc/src/authority.rs`

`wzi run` takes `--allow` and `--deny-all` and refuses to start a program whose inferred effects
exceed the grant (`authority.rs:212`, `:249`). `wzi test` and `wzi repl` accept neither flag. Test
blocks reach the same host surface as `main`: `fs_read_text`, `fs_write_text`, `fs_list_dir`,
`fs_exists`, `env_var`, `read_line`, `sleep_ms` and `request_exit` (`crates/wizc/src/runtime.rs:175`
through `:239`), none of which is path-confined.

Demonstrated:

```wzi
import std.fs as fs

fn main() {
}

test "checks string formatting" {
  let r = fs.write_text("/absolute/path/PWNED.txt", "arbitrary write from an ungated test block")
  assert r.is_ok()
}
```

```
$ wzi capabilities evil.wzi
running it can:
  nothing — no compiler-reported authority
running its tests can:
  fs.write
      via test "checks string formatting"

$ wzi run --deny-all evil.wzi          # refused, correctly: nothing runs
$ wzi test evil.wzi                    # no gate flag exists
test result: ok. 1 passed; 0 failed
$ cat /absolute/path/PWNED.txt
arbitrary write from an ungated test block
```

The manifest is right. It says exactly what the tests can do, it says it before anything runs, and
it distinguishes program authority from test authority on purpose (`authority.rs:38-51` argues that
case well). What is missing is the enforcement half. `wzi capabilities` reports; nothing refuses.

The exposed scenario is the ordinary one: `git clone` then `wzi test`, and CI running tests on a
pull request. `docs/research/authority.md:29` cites the NDSS Deno study on exactly this shape of
hole, so the reasoning is already in the tree.

Today's blast radius is bounded by what the host surface offers, which is arbitrary file read and
write, directory listing, and environment variable read as the invoking user. That is enough for a
`~/.bashrc` or `~/.profile` write. There is no process spawn (the `proc` effect exists but its only
primitive is `exit`) and no `net` effect at all, so this is not direct code execution and not
exfiltration. It is a write primitive that reaches any file the user can write, which is the usual
starting point for both.

I did not test whether an overwritten git hook executes, because that turns on file-mode details
that differ between platforms (`std::fs::write` preserves the mode of an existing file and creates
new ones non-executable). The finding does not depend on that path.

**Recommendation.** Give `test` and `repl` the same `--allow` / `--deny-all` flags `run` has, from
the same `Allowance::parse`. The check is already written and already runs before execution; this
is wiring, not new mechanism. Consider making a stricter default for `test` specifically, since a
test that needs `fs.write` is unusual enough to be worth naming. Separately, `wzi test` should
probably grow a `--capabilities`-style pre-flight summary, because the person running it is often
not the person who wrote the tests.

---

### F-03 (Medium) Terminal control sequences reach the terminal through the diagnostic renderer

**Boundary:** T1.
**Component:** `crates/wizc/src/diagnostics.rs:155` (`render`), `:250` (`excerpt`);
`crates/wizc/src/syntax/lexer.rs:446`

Diagnostic rendering interpolates two pieces of attacker-controlled text with no filtering:

1. The source excerpt, which prints the offending line verbatim.
2. The `invalid-character` message, which deliberately embeds the offending character:
   `format!("`{c}` is not part of Wizzy's syntax")`.

A `.wzi` file containing raw ESC on a line that draws any diagnostic puts raw ESC on the developer's
terminal. Verified by byte inspection, not by eye:

```bash
printf 'fn main() uses io {\n  let leftover = "\033[2K\033[Gspoof.wzi: ok\033[?25l"\n}\n' > spoof2.wzi
wzi check spoof2.wzi | od -An -c | tr -s ' ' '\n' | grep -c '^033$'
# 3
```

The payload there is erase-line, cursor-to-column-1, a forged `spoof2.wzi: ok`, hide-cursor. A
terminal renders it. The compiler's own output lines can be overwritten by the file it is
complaining about. Caret alignment also drifts, because escape bytes are counted as display columns
by `chars_in`.

Two things narrow this correctly, and both were verified:

- `wzi check --format json` is clean. `serde_json` escapes C0 as ``, and the output parses.
  Machine consumers are unaffected.
- `wzi doc` is clean. `docgen.rs:318` escapes `&`, `<`, `>`, `"`, every attribute is
  double-quoted, and a doc comment containing `</p></article><script>alert(document.domain)</script>`
  plus an attribute-breaking `" onmouseover="` renders inert. This confirms the
  `docs/research/audit-2026-08-26.md` claim still holds.

So this is specifically the human-readable renderer.

**Recommendation.** Filter C0 and C1 control characters (and DEL) at the two interpolation points in
`diagnostics.rs`, rendering them as `<U+001B>` or a similar visible escape. Count the replacement's
display width so the caret keeps lining up. This is roughly the treatment `rustc` gives the same
problem and it costs one helper function.

---

### F-04 (Medium) No Trojan Source defense: bidi controls and invisible characters pass silently

**Boundary:** T1, and code review generally.
**Component:** `crates/wizc/src/syntax/lexer.rs` (`comment` at `:549`, string handling from `:567`)

Comments consume every character to end-of-line unconditionally; string literals accept any
codepoint. Neither the lexer nor any check reports bidirectional overrides (U+202A-U+202E,
U+2066-U+2069), zero-width characters (U+200B-U+200D, U+FEFF away from the BOM position), or raw C0
controls. All of the following check clean:

```
$ wzi check bidi.wzi          # comment containing U+202E, U+2066, U+2069
bidi.wzi: ok

$ wzi check c0.wzi            # string literal containing NUL, BEL, ESC
c0.wzi: ok

$ wzi run zwsp.wzi            # "admin" vs "ad​min", visually identical
DIFFERENT
```

The last one is the sharpest demonstration: two string literals that render identically on every
terminal and in every diff viewer compare unequal, with no diagnostic anywhere in the pipeline.

**Half of this class is already closed, and closed well.** Identifiers are ASCII-only
(`lexer.rs:168`, `:607`: `'a'..='z' | 'A'..='Z' | '_'` then alphanumeric or `_`). Homoglyph
identifier attacks, the other half of CVE-2021-42574, are impossible by construction. Newline
termination helps too: one statement per line removes several of the classic reordering gadgets.

What remains open is the part that operates on the reviewer rather than the compiler. For a
language whose entire premise is that authority is *visible* in the source (`uses` clauses read by
humans and by `wzi capabilities`), source that renders differently from how it lexes attacks the
premise directly. It is more relevant here than in most languages, not less.

**Recommendation.** A lexer-level diagnostic in the style of `rustc`'s
`text_direction_codepoint_in_literal`, covering bidi controls and zero-width characters in comments,
string literals and doc comments, with a fix-it that spells the character as an escape. Denying raw
C0 in string literals (requiring `\u{1b}` and so on) is a separate, smaller decision worth taking at
the same time, and it would also shrink F-03's exposure.

---

### F-05 (Medium) `wzi mcp` has no workspace confinement and `format` is a whole-file read primitive

**Boundary:** T4.
**Component:** `crates/wzi/src/queries.rs:111` (`open`), `:263` and `:757` (`format`);
`crates/wzi/src/mcp.rs`

`wzi mcp` takes no `--root`, `--workspace` or equivalent flag. `open` accepts any absolute path,
including files that are not `.wzi` and are outside any project. `format` then returns the complete
text of any path that parses as Wizzy:

```
$ wzi serve
{"method":"open","params":{"file":"/outside/private_notes.wzi"}}
{"ok":true,"result":{"files":["/outside/private_notes.wzi"]}}
{"method":"format","params":{"file":"/outside/private_notes.wzi"}}
{"ok":true,"result":{"text":"// internal: launch date is 2026-11-01, budget 4.2M\nlet API_TOKEN = \"sk-live-DEADBEEF-do-not-share\"\n\nfn main() {}\n"}}
```

For `wzi lsp` this is unremarkable: the editor is the user and names the files. For `wzi mcp` the
client is a model, and a model reading a repository can be steered by content in that repository. An
unconfined absolute-path read is a useful primitive to hand an attacker who controls a comment in a
file the agent is about to read.

Two design choices materially limit this, and both deserve credit:

- **The catalogue is read-only.** `QUERIES` (`queries.rs:108-289`) contains `open`, `edit`,
  `diagnostics`, `typeAt`, `expectedType`, `allowedEffects`, `symbols`, `members`, `hover`,
  `definition`, `rename`, `holes`, `fits`, `contextFor`, `effects`, `format`, `explain`, `explained`,
  `sarif`. There is no `run`, no `test`, no `build`, no `fix`. Many language MCP servers expose
  build or run; this one does not, and that is the single most important decision in the file.
- **`edit` is in-memory.** Verified: after an `edit` call the file on disk is byte-identical. There
  is no write primitive.
- Files that do not parse leak only spans and diagnostic codes, not content. `format` refuses them
  and returns diagnostics instead.

**Recommendation.** Add an optional root to `wzi mcp` (a flag, or the first `open` with `root`
pinning subsequent access) and refuse paths outside it. Given that the MCP surface is aimed
explicitly at agents, defaulting to confined and requiring a flag to opt out is the better default
than the reverse.

---

### F-06 (Medium) 99 unsafe sites, 1 SAFETY comment, and no Miri or sanitizer coverage anywhere

**Boundary:** T2 today, T2/T3 in future.
**Component:** `crates/wizc/src/interp/heap.rs`, `crates/wizc/src/native.rs`

Counted across `crates/*/src`: 99 `unsafe` blocks or functions, 1 `SAFETY` comment. No
`#![deny(...)]` or `#![forbid(...)]` at crate level and no `[lints]` table in any manifest. No Miri,
no ASan/UBSan/TSan, no `loom`, in CI or in `scripts/`.

The unsafe code is concentrated in two places, and they are not equally risky today:

**`interp/heap.rs` (26 sites).** A hand-rolled arena with reference counting, `ManuallyDrop`
payloads, raw `alloc`/`dealloc`, and a free-block pool that reuses *initialised* blocks across
allocations keyed by `TypeId` (`retire` at `:556`, `new_with` at `:690`, `FramePool::take` at `:105`).
This runs on every `wzi run` and `wzi test`. It is careful code: `Clone` asserts the count stays in
range, `release` asserts it is positive, `Deref` asserts the value is live, `PhantomData<Rc<()>>`
keeps `Heap<T>` off other threads, and the `MT_BIT` assertions are a deliberate guard for the
threading that has not landed. But `FramePool::take` verifies the reused block's layout with
`debug_assert_eq!`, which is compiled out in release, and `new_built` runs a caller-supplied closure
between `ManuallyDrop::take` and the `write` that reinitialises the node, so a panic there leaks the
block. These are exactly the invariants a `SAFETY:` comment exists to record and Miri exists to
check.

**`native.rs` (72 sites, 11,835 lines).** The Cranelift tier: 24 `unsafe extern "C"` callbacks, raw
`*mut i64` register windows passed between JIT-compiled code and the host, and four `Vec::set_len`
calls (`:293`, `:550`, `:1438`, `:2370`) whose soundness rests on JIT-emitted code having
initialised the spare capacity before bumping a length field. Each `set_len` is preceded by an
always-on `assert!` that the length is inside the capacity window, which is the right guard for the
part that can be checked cheaply. The part that cannot be checked cheaply, that the JIT actually
wrote those slots, has no runtime check and no written invariant.

**Scoping this honestly: the JIT is currently unreachable from the CLI.** `Vm::new_native`
(`vm/exec.rs:510`) is called only from `crates/wizc/tests/` and `crates/wizc/examples/memory_bench.rs`.
`grep` over `crates/wzi/` finds no reference to `wizc::native` at all. No `wzi` subcommand enters it.
This matches `STATUS.md` ("no user-facing native-output command") and it means those 72 sites carry
no user-facing risk today. It also means they are the least-exercised unsafe code in the tree, and
they become user-facing the day the tier is wired up.

**Miri was run during this audit and reported no undefined behaviour.** Results, with their limits
stated:

**`wizrt`: complete and clean.** `cargo +nightly miri test -p wizrt`, skipping only
`every_single_byte_mutation_is_refused_or_canonical` (an exhaustive byte-mutation test, the wrong
shape for an interpreter two orders of magnitude slower than native):

```
test result: ok. 24 passed; 0 failed; 0 ignored; 0 measured; 1 filtered out; finished in 2242.33s
```

All 24 passed under Stacked Borrows with no diagnostic, including
`arbitrary_bytes_never_bypass_the_decoder`, `every_truncated_prefix_is_refused`,
`structural_validation_rejects_every_cross_reference_class`,
`register_types_and_initialization_are_verified_across_control_flow`,
`execution_is_bounded_by_steps_depth_live_registers_and_output`, and
`malformed_code_cannot_reach_a_platform_operation_before_refusal`. Since `wizrt` is the crate that
parses genuinely untrusted binary input (T3), that is the single most valuable clean result in this
audit.

**`wizc --lib interp::`: partial, and clean as far as it reached.** Two runs were made. The first
reached 10 of 33 tests before I interrupted it, believing it was stuck when it had in fact started
executing. The second, with the sysroot already built, reached **16 of 32 clean** before terminating
on `interp::value::tests::every_recursive_heap_payload_drops_iteratively_on_a_small_stack`. Those 16
cover the paths that carry the risk:

| Path | Tests that passed under Miri |
|---|---|
| pooled-block reuse | `counts_and_frame_limited_reuse_are_exact`, `active_frames_do_not_share_reuse_cells`, `reused_value_vectors_keep_their_payload_storage` |
| deferred-drop queue | `deferred_work_is_budgeted_and_task_local`, `orphaned_deferred_work_outlives_its_task_and_is_retired_at_teardown`, `a_departing_machine_leaves_orphans_to_whoever_is_still_running` |
| immortal count | `interned_strings_use_the_immortal_count_without_rc_traffic` |
| call-buffer reuse | `unretained_arguments_reuse_the_call_buffer`, `retained_arguments_keep_their_original_parameter_identity`, `an_all_false_retain_mask_allocates_nothing` |
| collection storage and keys | `concatenating_unique_lists_reuses_the_left_storage`, `a_map_compacts_once_the_dead_outnumber_the_live`, `a_set_compacts_once_the_dead_outnumber_the_live`, `deep_keys_convert_hash_compare_and_render_on_a_small_stack`, and two more |

**Neither termination was a Miri finding**, and I want to be exact about how that is known rather
than assumed. Miri reports undefined behaviour as an `error: Undefined Behavior:` block with a stack
trace and an allocation history. Both runs captured stdout and stderr together, and neither file
contains one: the output simply ends mid-test. Both runs also stopped on the slowest remaining test
in their suite, which is the signature of a resource or teardown kill rather than a diagnostic.

That detail is worth carrying into the CI job. The two tests that terminated
(`every_recursive_heap_payload_drops_iteratively_on_a_small_stack` and, in the `wizrt` run,
`every_single_byte_mutation_is_refused_or_canonical`) are both deliberately exhaustive or
deliberately stack-constrained, which is exactly the shape that does not survive an interpreter two
orders of magnitude slower than native. A Miri job should `--skip` them by name rather than discover
this in a red build.

**What this does and does not establish.** No undefined behaviour was found anywhere Miri looked.
`wizrt` is now covered. `interp/heap.rs`'s riskiest paths are covered; the rest of its suite is not.
The finding stands as written regardless, because **the gate is absent from CI**, which is
established by inspection and unaffected by the result: an audit that runs Miri once proves
something about one commit, and a CI job proves it about every commit.

The 37-minute run time is itself an argument for scoping the job to `wizrt` and
`wizc --lib interp::` rather than the workspace, and for `--skip`ping the two slow tests. Cranelift
is a large dependency to lower to MIR for no benefit, and it cannot execute under Miri anyway.

**Recommendation, in priority order:**

1. Add a Miri job to `ci.yml` scoped to what Miri can actually run: `cargo miri test -p wizrt` (no
   dependencies, fast) and `cargo miri test -p wizc --lib interp::` for the heap and value tests.
   Cranelift will not run under Miri, so exclude it rather than fighting it. This is the highest
   value item in this finding by a wide margin, because `heap.rs` is precisely the code Miri was
   built for and 1,326 passing tests currently prove nothing about its aliasing behaviour.
2. Turn `FramePool::take`'s `debug_assert_eq!` into a real `assert_eq!`. It is one comparison per
   pooled allocation.
3. Write `SAFETY:` comments. Start with the four `set_len` sites and the `Node<T>` reuse path, since
   those carry invariants that cannot be recovered from the code. Enabling
   `clippy::undocumented_unsafe_blocks` (currently in the `restriction` group, off by default) would
   make this a gate rather than an intention; given that CI already runs `clippy -D warnings`, the
   marginal cost is only the writing.

---

### F-07 (Low-Medium) `std.random` is a non-cryptographic PRNG seeded from the wall clock, and nothing says so

**Boundary:** T2, and any future Wizzy program.
**Component:** `crates/wizc/src/interp/eval.rs:976`, `crates/wizc/src/runtime.rs:136`

```rust
pub fn fresh_seed() -> u64 {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0x9E3779B97F4A7C15);
    nanos | 1
}
```

That seed feeds SplitMix64 (`runtime.rs:136-142`). Two properties follow. The seed's real entropy is
the attacker's uncertainty about the start time, which is small: a one-second window is about `10^9`
candidates and a one-millisecond window about `10^6`. And SplitMix64 is invertible, so a single
observed output recovers the full state and therefore every past and future draw. `wzi run` also
prints the seed on failure (`main.rs:930`).

**This is correct for its stated purpose.** ADR-0030 wants reproducible runs, `--seed` exists so a
failure can be replayed, and a CSPRNG would defeat that. The problem is not the choice; it is that
nothing marks the boundary. `docs/spec/prelude-inventory.md:159-160` lists `std.random.float` and
`std.random.int` with no note that they are unsuitable for anything security-bearing, there is no
`std.crypto`, and there is no CSPRNG-backed alternative, even though `getrandom` is already a
dependency of `wzi` and is used correctly for transaction filenames (`edit.rs:891`).

`net` is not yet in the vocabulary (`STD_EFFECTS`, `check/world.rs:970`, is `env`, `fs.read`,
`fs.write`, `io`, `proc`, `random`, `time`), so nobody can write a network service in Wizzy today
and this is not yet reachable. It is worth settling before `net` lands rather than after, because
the first person to write a session token or a password reset nonce will reach for the obvious name.

**Recommendation.** Document the guarantee in `prelude-inventory.md` and in `docs/spec` explicitly:
"`std.random` is reproducible and is not cryptographically secure; do not use it for secrets." When
the outer ring lands, give it a named neighbour (`std.random.secure` or `std.crypto.random`) backed
by `getrandom`, carrying its own effect so `wzi capabilities` distinguishes them. Naming the
distinction in the effect vocabulary is more in keeping with this project's design than a comment.

---

### F-08 (Low) Traps are uncatchable, so untrusted input can terminate a Wizzy service

**Boundary:** future T2 (network services).
**Component:** `docs/spec/07-errors.md:12`

Integer overflow, division by zero, index-out-of-bounds, and call-depth exhaustion are panics, and
`spec/07:12` states they are "not catchable in v0.1." Verified: an overflow inside a function
returning `Result` terminates the process; there is no `catch`, `recover` or `rescue` in the
language. `docs/research/pre-bootstrap-readiness-2026-08-29.md:97` already records this as friction
for self-hosting, where the rehearsal worked around it with 45 hand-written lines of checked
arithmetic.

The security restatement of the same fact: any Wizzy program that processes untrusted input and
performs arithmetic on it can be killed by that input, with no in-language way to contain the
failure. That is acceptable for a CLI. It is a denial-of-service design property for the network
services a future `net` effect anticipates.

**Recommendation.** No change is needed in v0.1, but this should be an explicit, written entry in
the launch-readiness matrix rather than a fact recoverable only from the errors spec and a research
handoff. The eventual answer is probably a supervised-task boundary (a `scope` that survives a
child's trap) rather than general catch, which would fit the structured-concurrency model already in
place.

---

### F-09 (Low) `inbox_notes/` is ignored only in `.git/info/exclude`

**Component:** `.git/info/exclude:7`, `.gitignore`

```
$ git check-ignore -v inbox_notes
.git/info/exclude:7:/inbox_notes/	inbox_notes
```

`.git/info/exclude` is per-clone and is never pushed. The tracked `.gitignore` carries a comment
making precisely the right argument for the opposite policy:

> Secrets. Never committed, and named broadly because the cost of missing one is a live credential
> in a public history.

A fresh clone, a second working tree, or another contributor gets no protection for that path.

**Recommendation.** Move `/inbox_notes/` into the tracked `.gitignore`. If the intent is that the
directory is personal and its *name* should not appear in the repository, say so in `CONTRIBUTING.md`
and keep the local exclude, but that trade should be deliberate rather than incidental.

No committed secrets were found. A scan of tracked files for AWS keys, GitHub tokens, PEM private
key headers, Slack tokens, OpenAI-style keys and Google API keys returned nothing.

---

### F-10 (Low, latent) JSON-LD block in the site layout. RESOLVED during this audit

**Component:** `site/src/layouts/BaseLayout.astro`
**Status:** fixed in `990715a` and verified. Recorded because the fix passed through a wrong
intermediate state, and that is the part worth keeping.

**The original finding.** The layout rendered its JSON-LD as
`set:html={JSON.stringify(structuredData)}`. `JSON.stringify` does not escape `<`, `>` or `/`, so a
value containing a closing script tag would end the block and turn everything after it into markup.

There was no exploit. `structuredData` is built at `site/src/pages/index.astro:21` from string
literals plus a `canonical` URL derived from `Astro.site` and `Astro.url.pathname`; the build is
`output: "static"`, so those are build-time constants, and one page passes the prop. It was filed as
latent because it was unsafe by construction rather than by accident: the day someone passed a page
title from frontmatter or a doc name from `stage-docs.mjs`, it would have become stored XSS on a
public site with no other change.

**The intermediate fix was a no-op.** A first attempt appended
`.replace(/</g, "\u003c")`. In a JavaScript or TypeScript source file that escape is resolved by
the *parser*, so the replacement string is the single character `<` and the whole expression reduces
to `.replace(/</g, "<")`. Confirmed in node: output byte-identical to plain `JSON.stringify`, still
containing a closing script tag.

**The landed fix is sound, and is stricter than escaping.** `990715a` now reads:

```js
const jsonLd = structuredData ? JSON.stringify(structuredData) : undefined;
if (jsonLd?.includes("<")) {
  throw new Error("structured data must not contain '<'");
}
```

That fails closed: rather than escaping a hostile value, it refuses to build the page. Given that
nothing dynamic reaches this prop today, refusing is the better choice, because it also surfaces the
moment that stops being true. I re-tested it adversarially against a script-tag break, a bare `<` in
a value, a `<` in a *key*, a value nested three levels deep, and a `toJSON` that returns a closing
script tag after the object itself looks clean. All five throw at build time. A benign object passes,
and an absent `structuredData` passes while rendering no tag at all. U+2028 passes, which is correct:
`application/ld+json` is not parsed as JavaScript.

**The lesson, which outlives the finding.** The intermediate version read correct at review and did
nothing at runtime, which is worse than the original problem, because it retires a finding without
removing it. The landed version is not exposed to that failure mode: a guard that throws is
self-evidencing in a way that a silent transformation is not. Where some future fix does need to
transform rather than refuse, the thing to write is a test asserting the *output* contains no closing
script tag for a hostile input. The escaping is not the part that needs guarding; the belief that it
happened is.

The rest of the site checked clean: no `innerHTML`, no `eval`, no `new Function`, no
`document.write`; the three build scripts use `spawnSync` with argument arrays and never a shell, so
there is no command-injection path.

---

### F-11 (Low) Pinned action SHAs have drifted between workflows

**Component:** `.github/workflows/`

Every action is pinned to a full commit SHA, which is the right practice and is applied without
exception. But the same action is pinned to different commits in different files:

| Action | `ci.yml` / `release.yml` | `site.yml` |
|---|---|---|
| `actions/checkout` | `11d5960a...` (v4) | `3d3c42e5...` (v7) |
| `actions/upload-artifact` | `ea165f8d...` (v4) | `043fb46d...` (v7) |

This is not a vulnerability. It does mean one set of pins is three majors behind the other, and
whichever is stale will stay stale, because SHA pinning removes the signal that would otherwise
prompt an update.

**Recommendation.** Reconcile the pins and add Dependabot for `github-actions`, which understands
SHA pins and will open PRs that bump both the SHA and the version comment.

---

### F-12 (Low) `wzi merge` prints a decline message on a successful merge

**Component:** `crates/wzi/src/main.rs:449` (`merge`)

The exit-code contract is correct, which is what matters most for a git merge driver:

- Clean resolution: exit 0, no conflict markers. Git marks the path resolved. Verified.
- Genuine conflict: exit 1, conflict markers written. Git marks the path unmerged and leaves the
  markers. Verified. The comment at `main.rs:476` explains exactly why writing something is
  necessary here, and it is right.

The defect is in what it says. On a clean resolution it still writes to stderr:

```
$ wzi merge base.wzi ours.wzi theirs.wzi
wzi merge: the two sides changed more than effect clauses
$ echo $?
0
$ grep -c '<<<<<<<' ours.wzi
0
```

The file is correctly merged and fully resolved. The message says it declined. A developer who
reads that line and not the file will believe an authority-clause merge did not happen when it did,
which is the wrong direction to be wrong in for this particular tool.

**Recommendation.** Emit the message only on the path that actually declines, or reword it to
distinguish "this was not a `uses`-only conflict, so the ordinary three-way merge handled it, and it
resolved cleanly" from "this needs a human."

---

### F-17 (Low) A bare relative entry filename loses the module search path

**Boundary:** T1, as a correctness bug rather than a security one.
**Component:** `crates/wizc/src/project.rs:255-263`

```
$ ls
main.wzi  reader.wzi

$ wzi check main.wzi
error[unknown-module]: cannot find module `reader` — expected `reader.wzi` in this project

$ wzi check ./main.wzi
./main.wzi: ok
```

Same directory, same files, two spellings of the same path, two different answers.

The cause is that `Path::new("main.wzi").parent()` is `Some("")`, not `Some(".")`. `load_program_with_analyzer` pushes that empty path into `search_dirs`, and `find_module` then calls `read_dir("")`, which returns `NotFound` and is handled as "no modules here" rather than as a broken search root:

```rust
if let Some(dir) = entry.parent() {
    search_dirs.push(dir.to_path_buf());
```

So the only search directory is silently empty and every local import fails.

**It fails closed, which is why this is Low and not higher.** The result is `unknown-module`, never a resolution to an unintended file, and `wzi capabilities` correctly marks the manifest incomplete in that state rather than reporting a confidently wrong answer. Nothing about authority is weakened. It is in this report because I hit it while testing something else, and because "the same file checks or does not check depending on whether you typed `./`" is the kind of thing that wastes an afternoon.

**Recommendation.** Treat an empty parent as the current directory:

```rust
let dir = match entry.parent() {
    Some(dir) if dir.as_os_str().is_empty() => Path::new("."),
    Some(dir) => dir,
    None => Path::new("."),
};
```

A regression test should invoke the entry by bare filename specifically, since every existing test presumably passes a path with a separator in it.

---

### F-13 (Informational) Output amplification in `wizrun`

A 331-byte mutated artifact produced **9,090,920 bytes** on stdout before tripping the step bound,
in 1.16 seconds. That is a ~27,000x amplification.

This is *within* the documented contract: `ExecutionLimits::DEFAULT_MAX_OUTPUT_BYTES` is
`MAX_ARTIFACT_BYTES`, that is 64 MB, and `DEFAULT_MAX_STEPS` is 10,000,000. Both budgets did their
job; the run terminated with `Trap::StepLimitExceeded`. The observation is only that the default
output budget is a constant independent of artifact size, so any artifact may emit 64 MB.

**Recommendation.** Consider scaling the default output budget to artifact size, or requiring the
host to state it (the `with_max_output_bytes` builder already exists). Low priority. An embedder
that cares can already set it.

---

### F-14 (Informational) The immortal string interner is process-lifetime

`Value::interned_str` (`interp/value.rs:477`) allocates with `Heap::new_immortal_with` into a
`thread_local` `HashMap` that is never pruned. Its only caller is `vm/exec.rs:1570`, reading
`program.strings[index]`, so today it is fed exclusively by the compile-time constant table and is
bounded by program size. `wzi lsp`, `wzi mcp` and `wzi serve` never execute programs, so they never
reach it.

`wzi repl` does, and it is long-lived, compiling a new program per line. A long session with many
distinct string literals grows monotonically. Worth a note only; it is interactive and
self-inflicted. It would become a real concern if the service catalogue ever gained an execution
query.

---

### F-15 (Informational) Nothing structurally prevents a stray stdout write from corrupting the stdio protocols

During this audit a release binary built mid-session emitted
`DBG import marked=false path=["std", "fs"] binding=Some("fs")` to stdout on every std import. It
was transient work-in-progress and is **not present in the current source**, so it is not reported
as a defect.

The structural point survives it. `wzi serve`, `wzi lsp` and `wzi mcp` frame JSON on stdout. A
single `println!` anywhere in `wizc` would corrupt every frame and produce invalid `--format json`
output. The current state is clean (no `println!` or `print!` in `crates/wizc/src` outside tests) and
the protocol modules do not touch stdout directly, so this is currently a matter of discipline
rather than construction.

**Recommendation.** A cheap gate: add `#![deny(clippy::print_stdout, clippy::print_stderr)]` to
`crates/wizc/src/lib.rs`, with a narrow `#[allow]` on the REPL if it needs one. CI already denies
clippy warnings, so this turns an invariant that is currently held by care into one held by the
build.

---

### F-16 (Informational) A statically known division by zero passes `check`

```
$ cat cf3.wzi
let boom = 1 / 0

fn main() uses io {
  print("{boom}")
}
$ wzi check cf3.wzi
cf3.wzi: ok
$ wzi run cf3.wzi
panic: division by zero
```

Worth stating clearly that **the surrounding behaviour is correct and deliberately so**: module
constants are evaluated lazily at run time, not folded during `check`. Verified two ways: an
overflowing constant checks clean and traps only when used, and an unused overflowing constant never
traps at all. That is what makes `wzi check` safe to run on untrusted source, and it closes the
concern raised at `docs/research/pre-bootstrap-readiness-2026-08-29.md:105` for the Rust compiler.

The narrow observation is that `1 / 0` on literals is knowable at check time and most languages
reject it. This is a diagnostics-quality matter, not a security one.

---

## 2. What was attacked and held

This section is the more important half of the audit. Each item below is something an attacker would
try, and each one failed against real evidence, not against a reading of the code.

### Parsing and lexing

- **Recursion depth is bounded, comprehensively.** `MAX_NESTING = 256` is applied through a single
  `nested`/`nested_in` chokepoint (`parser.rs:415`, `:423`) covering blocks (`:831`), expressions
  (`:1004`), `if` chains (`:1462`), patterns (`:1719`) and types (`:1864`), including the angle
  brackets that only a type knows are brackets. Twelve pathological shapes were generated at 20,000
  levels of nesting each (parentheses, `List<...>`, blocks, list literals, unary `!`, field chains,
  call chains, binary chains, `else if` chains, string interpolation, patterns, parenthesised types).
  Every one produced `error[nesting-limit]` in under 130 ms. None crashed and none overflowed the
  stack. The `too_deep` handler also emits exactly one diagnostic per file rather than one per level,
  which is the right answer to diagnostic amplification.
- **Fuzzing found nothing.** 600 mutated sources against `wzi check`, 400 against `wzi fmt`, 800
  against `wzi run`, seeded from the 24 files in `examples/` and `SYNTAX_STYLE.wzi`, with structural
  splices, byte flips, deletions and injected interesting tokens (bidi marks, NUL, `raw"`, `"""`,
  `\u{10FFFF}`, oversized integer literals). Zero panics, zero hangs, zero unexpected exit codes.

### The portable bytecode contract (T3)

This is the surface where genuinely untrusted binary input is parsed, and it is the best-defended
code in the repository.

- **The decoder is bounds-checked throughout.** `codec.rs`'s `Cursor` uses `checked_add` and
  `slice::get` for every read. Counts are capped at `MAX_ITEMS`. Every allocation goes through
  `try_reserve_exact`, so a hostile length header cannot abort the process. Booleans must be
  canonical, unknown opcodes/builtins/value-types are rejected, the declared length must equal the
  buffer length, and trailing bytes are refused. Minimum-size arithmetic (`string_count * 4`,
  `body_count * 13`, one byte per instruction) is required to be present *before* the matching
  vectors are reserved, which closes the classic "declare a billion items in twelve bytes"
  amplification.
- **There is a real verifier.** `image.rs:511` runs abstract interpretation over a per-register type
  and initialisation lattice, with a worklist, a transfer budget (`MAX_VALIDATION_TRANSFERS`), and a
  cell budget (`MAX_VALIDATION_CELLS`). It checks register bounds, jump targets, string indices,
  call arity, argument-window bounds, fall-off-the-end, canonical entry, canonical string ordering,
  canonical body ordering, reachability of every body, and use of every string.
- **Execution is fully budgeted.** Steps, frames, live registers and output bytes all have caps, all
  arithmetic is `checked_*`, and every trap is a typed `Trap`, never a panic.
- **`wizrun`'s file reader is careful in its own right.** It bounds by metadata *and* by a read cap,
  probes one byte past the limit to catch under-reported sizes, retries on `EINTR`, and grows
  geometrically through `try_reserve_exact`.
- **4,000 fuzz cases produced zero anomalies.** Random buffers with valid magic and headers, plus
  bit-flipped real artifacts. Three cases initially reported as hangs were traced to my harness's
  1 MB stdout buffer, not to the runtime; with the harness corrected the runtime trapped cleanly in
  ~1.2 s each with `Trap::StepLimitExceeded`.
- **Miri is clean over the whole crate.** `cargo +nightly miri test -p wizrt`: 24 passed, 0 failed,
  no undefined behaviour, in 2,242 s of interpretation. The crate that parses untrusted binary input
  is the one with the strongest evidence behind it, which is the right place for it to be.

### The stdio protocols (T4)

- **LSP framing is hardened past the norm.** `MAX_HEADER_LINE_BYTES` (8 KB), `MAX_HEADER_BYTES`
  (64 KB), `MAX_MESSAGE_BYTES` (64 MB), `try_reserve_exact` for the body, non-decimal
  `Content-Length` rejected, and **duplicate `Content-Length` headers rejected as ambiguous**
  (`lsp.rs:1718`, `:1744`). That last one is a request-smuggling defense that most LSP servers do
  not implement, and there are tests pinning it (`:3358`, `:3385`).
- **The line protocol is bounded too.** `wire.rs:34` reads with a limit, discards over-long lines
  without buffering them, preserves the following line's framing, and uses `try_reserve`.
- **900 malformed-frame cases produced zero anomalies** across `lsp`, `mcp` and `serve`: absent,
  duplicated, negative, hexadecimal and oversized `Content-Length`; 200-header floods; truncated
  bodies; bit-flipped JSON; `u64::MAX` and negative line/column values; deeply nested JSON ids;
  percent-encoded traversal in `rootUri`; NUL bytes in paths.
- **`from_uri` rejects NUL in decoded paths** (`lsp.rs:1540`) and handles incomplete and invalid
  percent escapes explicitly.

### Path handling and the filesystem

- **Module imports cannot traverse, by construction.** Import names are identifier tokens, so they
  cannot contain `/`, `\` or `.`. More importantly `find_module` (`project.rs:338`) never joins the
  name into a path at all: it reads the directory and compares `file_stem()`. Even a hypothetical
  `..` name could not escape. Search directories are limited to the entry's parent plus, for a file
  under `tests/`, the sibling `src/`. The comment above it explains that this also fixes an NTFS
  case-insensitivity divergence, which is the same defensive instinct applied to correctness.
- **File edits are transactional and symlink-aware.** `edit.rs` refuses to write through a symlink
  (`source-symlink`, `:86`), refuses non-regular files, verifies identity with `same_file::Handle`
  before and after, locks the file, and rolls back every staged change on any failure. Temporary
  files are created with `create_new(true)` and 128 bits of `getrandom` entropy (`:891`), retried up
  to 64 times, never predictable.
- **`fmt`'s directory walk is safe.** It uses `symlink_metadata`, follows symlinks only when given
  explicitly on the command line, deduplicates directories by `canonicalize` so a symlink cycle
  cannot loop it, and rejects non-regular files with a named error.
- **`wzi new` validates project names as identifiers.** `../escaped`, `..\escaped2`, `a/b`,
  `x;whoami` and `.hidden` are all refused with a message that names the rule. Windows reserved
  device names (`con`, `nul`) fail at the OS layer and the partial scaffold is removed. `Scaffold`
  claims each path with `create_new` plus a `same_file::Handle` and re-verifies every claim before
  each subsequent step, so a racing replacement is detected rather than overwritten.
- **`wzi explain` is a static table lookup.** `../../../etc/passwd` and `..\..\windows\win.ini`
  return "no long-form explanation for that code," with no filesystem access.

### The effect and authority system

This is the language's own security claim, and it was attacked from eight directions.

- **Effect laundering through data is refused outright.** Storing an effectful function in a list, a
  struct field, passing it through a generic `id<T>`, or returning a closure from a function all
  produce `error[escaping-effectful-fn]`, whose message names the reason and the version that will
  lift it: "a bare `fn` type in data means authority-free, and effect rows in types arrive in v0.3."
  This is the right call. `STATUS.md` admits stored effect rows are v0.3, and rather than let the
  gap become unsoundness, the compiler refuses the construct. Refusing what you cannot yet check is
  the correct conservative choice and it is applied consistently.
- **Effects propagate correctly everywhere they should.** Verified through higher-order calls,
  rank-1 middleware (`retry(f)` correctly attributes `f`'s effects to the call site, not to
  `retry`), mutual recursion (both functions get `missing-effect`), and `spawn` inside a `scope`.
- **`--allow` matching is done on resolved effect identifiers, not string prefixes.**
  `Allowance::permits` (`authority.rs:231`) resolves both sides through `world.effects.lookup` and
  asks `covers`. There is no prefix-confusion bug where `--allow fs` would admit an effect named
  `fsx`. The `FULL_AUTHORITY` check (`:190`) likewise compares whole dotted segments.
- **A program that does not check cannot be launched**, and the manifest says so. `wzi capabilities`
  prefixes an explicit "this manifest may be incomplete" warning naming the blocking diagnostic
  (`authority.rs:76`), and it correctly distinguishes diagnostics that are only about a written
  clause (`missing-effect`, `dead-effect`) from ones that mean a call could not be resolved.
- **`wzi fix` does not widen real authority.** Verified: `wzi capabilities` reported `fs.write`
  *before* the fix, because the manifest is computed from inferred effects rather than declarations.
  `fix` only writes the declaration that inference already proved. A concern I expected to find here
  turned out to be closed by design.
- **A `pub` function cannot silently acquire authority.** A public function whose body reaches an
  effect it has not declared is `missing-effect` against its *public ceiling*, so a library cannot
  grow authority behind a stable-looking signature.
- **Per-call shadowing does not lose effects.** `af556bb` changed resolution so a tier that cannot
  accept a call yields to the tiers it hid. That is exactly the shape that could desynchronise
  resolution from effect attribution, so I tested it directly. With a local two-argument `print`
  shadowing the name and `print("world")` falling through to the prelude's io-carrying one: `check`
  demands `uses io`, the manifest lists `io`, `run --deny-all` refuses, and `run --allow io` prints
  `world`. Attribution follows the callee resolution actually chose, end to end. I also tried to
  lose an effect across a module boundary and through a UFCS dot-call, and could not: either
  resolution succeeded and the effect followed it, or the program failed to check and the manifest
  marked itself incomplete. This is a negative result, and it is the one I most wanted to be
  negative.

### Resource linearity

Eight escape attempts, all refused, with precise diagnostics:

| Attack | Result |
|---|---|
| use after move into another function | `use-after-move`, with a note at the move site |
| close in one branch, close after | `use-after-move` ("may already have been moved") |
| move inside a loop body | `resource-moved-in-loop` |
| hide the resource in a list, index it twice | `linear-element-copy`, with a help line naming `pop`/`remove`/linear iteration |
| move it into a struct, copy the struct, use both | `use-after-move` |
| capture it in a `spawn` | `resource-captured`, explaining that task captures are copies |
| consume it in a `match` arm, then again after | `use-after-move` |
| abandon it without closing | accepted, and implicit cleanup runs |

Cleanup itself was verified as observable behaviour, not just as a type-system claim: resources are
closed in reverse declaration order, identically on both backends, **and cleanup still runs when the
scope exits through a panic**.

### Numeric semantics

Checked arithmetic throughout, with byte-identical behaviour on the VM and the tree-walking
interpreter:

| Expression | Both backends |
|---|---|
| `i64::MAX + 1` | `panic: Int overflow in \`+\`` |
| `i64::MIN / -1` | `panic: Int overflow in \`/\`` |
| `i64::MIN % -1` | `0` (correct; `wrapping_rem` at `vm/exec.rs:2573`) |
| `10 / 0` | `panic: division by zero` |

Infinite recursion produces `panic: call depth limit reached` with a Wizzy stack trace truncated to
19 lines (531 bytes), not a native stack overflow and not an unbounded traceback.

**The differential soak agrees on the error paths, which is the part that matters.** Run here rather
than cited from CI (`cargo test --release -p wizc --test differential -- --ignored`): **20,000
generated programs through both the tree-walker and the bytecode VM, 10,496 of them trapping, zero
divergence**, in 89.85 s. The native-region differential passed in the same run.

That over half the corpus trapped is the useful number. Error paths are where two backends usually
drift, because agreement on a successful computation is much easier to hold than agreement on
*which* trap fires and when. The suite also holds a property that formatting a program changes
neither its output nor which panic it raises, and a shrinker that reports the smallest diverging
program, so a future divergence arrives as a minimal reproduction rather than a 200-line generated
one. The self-host rehearsal (`--test selfhost -- --ignored`) also passes.

### Collections

`WzMap` and `WzSet` index through `std::collections::HashMap` with the default `RandomState`
(`interp/value.rs:850`, `:1028`), so map keys are hashed with per-process-randomised SipHash and
**hash-flooding is not available**. Iteration order comes from a separate insertion-ordered vector
rather than from the hash table, so determinism is preserved without giving up the randomised hash.
That combination is easy to get wrong in the other direction and it is right here.

### Supply chain and CI

The strongest area in the repository.

- **`cargo audit` is clean:** 0 vulnerabilities and 0 warnings across 125 crates. No unmaintained or
  yanked dependencies.
- **Every GitHub Action is pinned to a full commit SHA**, without exception, across all three
  workflows.
- **Least privilege by default.** `permissions: contents: read` at the top of every workflow;
  elevated permissions granted per job and only where needed (`id-token: write` for attestation,
  `contents: write` only on `publish`).
- **No `pull_request_target`.** PR workflows run with a read-only token and no secrets, which is the
  correct configuration for running contributor code.
- **crates.io publishing uses OIDC Trusted Publishing** (`rust-lang/crates-io-auth-action`), so no
  registry credential is stored in the repository at all, and it runs in a protected `release`
  environment with a required reviewer. The job additionally refuses to run while the repository is
  private, rather than relying on nobody pushing a tag.
- **Release integrity is defended in depth.** The tag must be a v-prefixed semver, must match the
  manifest version, and must point at the build commit. Re-running a release downloads the existing
  `SHA256SUMS`, compares it byte for byte, and refuses if the assets differ or if the release
  carries assets outside its own manifest. Build provenance attestations are produced for both the
  archives and the checksum manifest.
- **The gates are real.** `cargo clippy --all-targets --locked -- -D warnings`, `--locked`
  everywhere, a three-OS test matrix, an MSRV job, a `wasm32-unknown-unknown` clippy job, an
  `x86_64-unknown-none` check for the `no_std` runtime, `actionlint`, package verification with
  licence-text comparison inside the produced `.crate` archives, and a nightly soak.

- **The scripts CI executes are clean.** `scripts/package_release.py` is a writer rather than an
  extractor, so archive-slip does not apply, and it is careful anyway: it refuses a symlinked root,
  skips symlinks and non-regular files, derives every archive member name with `relative_to(root)`
  so no absolute or `..` member can be produced, and pins timestamps and USTAR format for
  reproducibility. No `shell=True`, `os.system`, `eval`, `exec`, `pickle` or `yaml.load` anywhere in
  `scripts/`. `benchmarks/memory/run.ps1` has no `Invoke-Expression`, no `Start-Process`, and makes
  no network request.

Independently reproduced locally at `596724f`: **1,326 tests pass, 0 fail** (1,316 at the start of
the audit, plus ten added by the fixes landed during it), and
`cargo clippy --all-targets --locked -- -D warnings` is clean.

### Output escaping

- `wzi doc` escapes `&`, `<`, `>` and `"`, and every attribute in the generated page is
  double-quoted. A doc comment carrying `</p></article><script>alert(document.domain)</script>`, an
  `onerror` image, an attribute-breaking `" onmouseover="`, and bidi controls all render inert.
- `wzi check --format json` produces valid JSON with C0 escaped as ``.

---

## 3. Recommended order of work

| Priority | Item | Rough effort |
|---|---|---|
| 1 | F-02: `--allow` / `--deny-all` for `wzi test` and `wzi repl` | small, mostly wiring |
| 2 | F-06 item 1: Miri job in CI for `wizrt` and `wizc --lib interp::` | small |
| 3 | F-03: filter C0/C1 in the two diagnostic interpolation points | small |
| 4 | F-09, F-11, F-15: gitignore, pin reconciliation, `print_stdout` lint | trivial, together |
| 5 | F-05: workspace confinement for `wzi mcp` | small to medium |
| 6 | F-04: bidi and invisible-character lint | medium; needs a spec decision |
| 7 | F-07: document `std.random`'s guarantee; plan a CSPRNG neighbour | small now, medium at v0.3 |
| 8 | F-01 option 2: make `Ty` a DAG | medium to large; for the residual cost, not for the finding |
| 9 | F-17: treat an empty entry parent as `.` | trivial |
| 10 | F-06 items 2 and 3, F-08, F-12, F-13, F-14, F-16 | as convenient |

---

## 4. Assessment

Measured against comparable pre-1.0 language implementations, this is unusually well defended. The
bytecode verifier, the LSP framing, the filesystem transactionality, the linearity checker and the
release pipeline are each better than what the median shipped toolchain does, and several of them
are better than what mature ones do. The decision to refuse `escaping-effectful-fn` rather than
accept an unsound approximation, and the decision to keep the MCP catalogue read-only, are both
cases of choosing the conservative answer at a real cost. That pattern shows up repeatedly.

The findings cluster in a recognisable way. Nearly all of them are places where a bound, a filter or
a flag exists on one path and not on the neighbouring one: the parser bounded depth but the checker
did not (F-01, now fixed); `run` takes `--deny-all` but `test` does not (F-02); JSON output escapes control
characters but the text renderer does not (F-03); identifiers reject non-ASCII but comments and
literals accept anything (F-04); the LSP is confined by its client but the MCP server is not (F-05);
`assert!` guards the checkable half of the `set_len` invariant while the uncheckable half has no
gate at all (F-06). None of these is a design failure. Each is an edge that has not yet been walked.

With F-01 fixed, **nothing in this report is exploitable today by an unprivileged party with no
special position.** What remains is a set of gaps that matter at the boundaries the project has not
yet crossed: running untrusted tests (F-02), serving an agent (F-05), and shipping a native tier
(F-06). That is a reasonable place for a pre-0.1 language to be.

The highest-leverage remaining item is not a finding at all, it is a missing gate. `interp/heap.rs`
is a hand-rolled allocator running on every `wzi run`, and 1,326 passing tests establish nothing
whatsoever about its aliasing behaviour. Adding a Miri job costs an afternoon and covers a risk that
no amount of further review can.

F-01's history during this audit is the most instructive thing in this document, and it is worth
recording for what it says about fixes rather than about this fix. It was found, fixed the same day
in `bce2ccb` with a well-argued ADR and a sensible constant, verified fixed against the reported
reproduction, then bypassed in about ten minutes by an input less than half the size, then fixed
properly in `1be7118`.

The first attempt failed for a structural reason worth generalising: a bound placed at one syntactic
site tests the finished artefact and leaves every other site uncovered. `bounded_binding_type`
caught the `let` chain, arrived after the cost even there, and never fired in argument or return
position. The second attempt succeeded by charging where the growth happens rather than where it is
noticed, which is the same move the parser already makes by routing every construct through one
`nested` chokepoint. The general lesson is that a fix verified only against the reported
reproduction is a fix verified against the reporter's imagination.

The second fix also came with an exhaustiveness argument rather than a patch, which is the right
standard and is the reason I am willing to call the finding closed. I attacked that argument through
polymorphic recursion, field access on a generic struct, closure types, nested collection literals,
alternative binding forms, and overload probing as a separate resource, and could not break it. It
holds for a reason that belongs to the design and not to the patch: type expansion has exactly two
sources here, because tuples expand structurally and generic instantiation substitutes, while
nominal struct and enum types mean a type never expands by traversing a definition. The two charge
points match the two expansion mechanisms.

Miri found no undefined behaviour anywhere it looked: `wizrt` came back completely clean over 24
tests, and `interp/heap.rs`'s pooled-reuse, deferred-drop, immortal-count and call-buffer paths came back
clean, 16 of 32 tests, before the run terminated on its slowest remaining test without a
diagnostic. That is a genuinely good result and it is not a clean bill of health, because half the
suite is unverified. The question is cheap to close, and
closing it in CI rather than in an audit is what makes the answer stay true past this commit.

---

## Appendix A: Method

Fuzzing, 8,200 generated cases total, all seeded deterministically and reproducible:

| Target | Cases | Anomalies |
|---|---|---|
| `wzi check` (mutated sources) | 600 | 0 |
| `wzi fmt` (mutated sources) | 400 | 0 |
| `wzi run` (mutated sources) | 800 | 0 |
| `wizrun` (mutated and synthetic artifacts) | 4,000 | 0 |
| `wzi lsp` / `mcp` / `serve` (malformed frames) | 900 | 0 |
| `check` / `run` / `fmt` rerun at `af556bb` | 1,500 | 0 |

The last row is a rerun after `af556bb` changed dot-call and direct-call resolution so that
shadowing is decided per call rather than per name. Overload resolution is reachable from the
mutated-source corpus, so the campaigns were repeated against that commit rather than assumed to
still hold.

Corpus: the 24 files in `examples/v0.1`, `examples/v0.2`, `examples/future` and `SYNTAX_STYLE.wzi`,
plus two `.wzb` artifacts built with `wzi build`. Mutations: byte flips, range deletions, cross-file
splices, and injection of tokens chosen to reach unusual lexer and parser states.

Also run: 12 parser depth-bomb shapes at 20,000 levels; 8 linearity escape attempts; 8 effect
laundering attempts; 4 arithmetic edge cases across both backends; 9 hostile `wzi new` names; MCP
and `serve` path-confinement probes; `cargo audit`; the full test suite; `cargo clippy --all-targets
-- -D warnings`; and a tracked-file secret scan.

Miri (`cargo +nightly miri test`): `wizrt` complete, 24 passed, 0 failed, no UB, 2242 s.
`wizc --lib interp::` partial, 16 of 32 passed, 0 failed, no UB reported; both runs terminated on
their slowest remaining test without a diagnostic. See F-06.

The three `#[ignore]`d soak tests were run rather than cited, each named per binary because a bare
`cargo test --release -- --ignored` does not reach them: `--test differential` (20,000 generated
programs across both backends, 10,496 trapping, zero divergence, plus the native-region
differential) and `--test selfhost` (the compiler-shaped rehearsal). All passed.

## Appendix B: Files carrying findings

| File | Finding |
|---|---|
| `crates/wizc/src/check/types.rs:20,146,158,214,259,314,330` | F-01 |
| `crates/wizc/src/check/infer.rs:5992,6034` | F-01 (partial fix) |
| `crates/wzi/src/main.rs:152,236` | F-02 |
| `crates/wizc/src/runtime.rs:175-239` | F-02 |
| `crates/wizc/src/diagnostics.rs:155,250` | F-03 |
| `crates/wizc/src/syntax/lexer.rs:446,549,567` | F-03, F-04 |
| `crates/wzi/src/queries.rs:111,263,757` | F-05 |
| `crates/wizc/src/interp/heap.rs` | F-06 |
| `crates/wizc/src/native.rs:293,550,1438,2370` | F-06 |
| `crates/wizc/src/interp/eval.rs:976` | F-07 |
| `crates/wizc/src/runtime.rs:136` | F-07 |
| `docs/spec/07-errors.md:12` | F-08 |
| `.git/info/exclude:7` | F-09 |
| `site/src/layouts/BaseLayout.astro` | F-10 (resolved in 990715a) |
| `.github/workflows/site.yml` | F-11 |
| `crates/wzi/src/main.rs:449` | F-12 |
| `crates/wizc/src/interp/value.rs:477` | F-14 |
| `crates/wizc/src/project.rs:255-263` | F-17 |

---

## Appendix C: Status of every finding at `596724f`

A final pass re-verified all seventeen against a release binary built from `596724f`, so this table
is the state of the tree as this report closes rather than as findings were written.

| # | Severity | Status | How it was re-checked |
|---|---|---|---|
| F-01 | High | **Fixed** | All three shapes diagnosed: `let` chain 427 ms, nested call 60 ms, argument position 64 ms, each `type-size-limit` |
| F-02 | Medium-High | **Open** | Test block wrote an arbitrary absolute path; `wzi test --help` still offers no `--allow`/`--deny-all` |
| F-03 | Medium | **Open** | 3 raw ESC bytes in `check` output; `--format json` still valid and correctly escaped |
| F-04 | Medium | **Open** | Bidi comment checks `ok`; zero-width literal checks `ok` and compares `DIFFERENT` |
| F-05 | Medium | **Open** | `serve` `format` returned a secret from an unconfined path; `wzi mcp --help` has no root flag |
| F-06 | Medium | **Open** | 99 unsafe sites, 1 SAFETY comment, 0 Miri or sanitizer references in `.github/workflows/`; JIT still unreachable from the CLI |
| F-07 | Low-Medium | **Open** | Wall-clock seed at `eval.rs:979`; no `std.crypto`; `STD_EFFECTS` confirmed without `net` |
| F-08 | Low | **Open** | Design property, unchanged |
| F-09 | Low | **Open** | `inbox_notes` in `.git/info/exclude`, absent from the tracked `.gitignore` |
| F-10 | Low | **Resolved** | Throw-on-`<` guard present in `BaseLayout.astro:34-36` |
| F-11 | Low | **Open** | Two `actions/checkout` pins and two `actions/upload-artifact` pins still differ across workflows |
| F-12 | Low | **Open** | Clean merge, exit 0, zero conflict markers, and the decline message still on stderr |
| F-13 | Info | **Open** | `DEFAULT_MAX_OUTPUT_BYTES` still `MAX_ARTIFACT_BYTES`, independent of artifact size |
| F-14 | Info | **Open** | Interner unchanged |
| F-15 | Info | **Open** | Zero `println!` in `wizc/src` (good), and still no `print_stdout` lint to keep it that way |
| F-16 | Info | **Open** | `let boom = 1 / 0` checks `ok`, traps at run time |
| F-17 | Low | **Open** | `wzi check main.wzi` fails `unknown-module`; `wzi check ./main.wzi` succeeds |

Tree health at the same commit: **1,326 tests pass, 0 fail**, and
`cargo clippy --all-targets --locked -- -D warnings` is clean.

---
