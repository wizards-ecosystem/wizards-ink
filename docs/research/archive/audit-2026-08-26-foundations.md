# Foundation and Recovery Audit — 2026-08-26

> **Archived 2026-09-06.** A closed audit, kept for the trail. Its findings, schedules and next
> steps describe the state it examined and are not live instructions; the facts it settled
> are owned by the records it names, by [STATUS.md](../../../STATUS.md) and by the
> [roadmap](../../../ROADMAP.md). Start from the [documentation map](../../README.md).

Status: **nonnormative evidence report**

Checkpoint scope: this report records the recovery snapshot that preceded ADRs 0069–0077
and the later foundation tranches. Unless a passage has an explicit later disposition,
“current” means current at that audited checkpoint. The live implementation queue and
completed follow-through are recorded in the
[syntax-lock handoff](syntax-lock-handoff-2026-08-26.md).

This audit reconstructs the six commits from `origin/main` through `9035c2e`, checks
the uncommitted resume handoff against the repository, and separates four things that the
handoff had mixed together:

1. implementation defects with reproducible counterexamples;
2. contradictions between accepted records, specification, and implementation;
3. accepted work that is simply unfinished;
4. hypotheses that need the evidence required by each ADR's revisit clause.

The spec and accepted ADRs remain authoritative. A finding here does not change the
language. A changed decision still needs a superseding ADR under
[CONTRIBUTING.md](../../../CONTRIBUTING.md).

## Post-audit disposition — safe-Rust value representation

The later Stage B checkpoint closes the two placeholder defects identified below.
Recursive payloads now live behind an `Rc`-backed `Heap<T>` whose last-owner path drains
children through an explicit worklist. A 120,000-level mixed value graph drops on a
512 KiB stack. `WzList` stores shared storage plus an offset and length; nested slices are
O(1), every observation is window-limited, shared mutation detaches the visible window,
and resizing normalizes before changing length. Unit laws cover hidden storage,
self-aliasing replacement, equality, order, rendering, and map keys; a differential
fixture covers sibling mutation, overlapping assignment, growth, shrink, and nested
writeback on both evaluators.

The exact claim is **stack-safe last-owner destruction of acyclic value graphs**. This
safe-Rust checkpoint remains eager and can use O(n) auxiliary space. It does not implement
the final engine's dead-object pointer reversal, deferred-free scheduler budget, raw
headers, RC insertion/elision, or reuse.

It also exposed a separate contradiction rather than proving RC complete. The implemented
reference-semantic `Channel<T>` can queue an escaping closure that captures that same
channel, but a closure ban is insufficient: an ordinary message can contain the same
channel directly. A task can also receive its own handle and return that handle inside its
result, leaving `TaskResult::Done` pointing back to its own heap node. ADR-0031's linear
endpoint design would not prevent the task-result cycle by itself. Identity-owned
payloads need one transitive data law before the no-cycle claim can hold.

```wzi
fn main() {
    let ch: Channel<fn() -> ()> = channel(1)
    ch.send(fn() { ch.close() })
}
```

The checker at the audited checkpoint accepted this with no diagnostics. The queue owned
the closure, whose escaping snapshot owned the same channel.

It also accepted the closure-free shape `Channel<Message>` where `Message` has a
`Channel<Message>` field and the queued message stores the sending channel itself. A
second executable reproducer sends a `Task<Knot>` its own handle through a channel and
returns `Knot.Link(handle)`. These counterexamples rule out both a function-only ban and
endpoint linearity as complete repairs.

## Recovery state

The implementation work was not paused in an unstaged Rust patch. It was committed as
`9035c2e`; the later worktree contained only a rewrite of
[the recovery ledger](recovery-ledger-2026-08-29.md) and an untracked
[AI-era research plan](ai-era-native-plan.md). The latter is a separate investigation,
not part of the syntax-freeze correctness checkpoint.

The six local commits combine:

- ADRs 0043–0068;
- prefix-`try` and `Never` control-flow expression work;
- line continuation, range values, callable fields, multiline strings, optional type
  syntax, finite Float behavior, Set and Deque;
- shut-token diagnostics and parser-depth recovery;
- extraction of hundreds of embedded Wizzy programs into fixtures.

The last item makes future migrations auditable, but combining it with nine semantic and
syntax mechanisms in one 836-file commit makes feature-by-feature review harder. Green
mechanical gates are necessary evidence, not a substitute for that review.

## Confirmed implementation defects

### R01. The ADR index was erased

`docs/decisions/README.md` became a zero-byte file in `79d5370`. Existing documentation
continued linking to it, so path-only link tests passed while the decision inventory had
disappeared.

Correction:

- restore the full inventory and add ADRs 0065–0068;
- add an integration test that compares numbered ADR files with the index exactly.

The invariant is inventory equality, not merely “the target path exists.”

### R02. A callback could retain shared mutable captures

[escape.rs](../../../crates/wizc/src/check/escape.rs) classified a function parameter as
nonescaping when every mention was the callee of a direct call. It made no distinction
between a synchronous call in the current body and the same spelling inside a nested
closure or `spawn`.

Two counterexamples expose the same root:

```wzi
fn run_twice(callback: fn() -> ()) {
    scope {
        let first = spawn callback()
        let second = spawn callback()
        first.join()
        second.join()
    }
}
```

A caller could pass `fn() { count += 1 }`. The callback was classified nonescaping, so
its `count` capture used a shared cell; both tasks then retained that cell. A returned
nested closure could likewise retain a callback whose direct invocation appeared only
inside the nested body.

That contradicts [spec chapter 5](../../spec/05-functions.md), which gives mutable captures
only to nonescaping closures, and [chapter 11](../../spec/11-concurrency.md), which says a
spawned task captures copies. The root correction treats nested closures and spawned
tasks as escape boundaries during callback analysis. Regression fixtures cover both
boundaries.

### R03. Recursive trait derivation forgot type arguments

[traits.rs](../../../crates/wizc/src/check/traits.rs) broke a recursive derivation cycle by
nominal struct or enum ID alone. While checking `Bad<Int>`, an occurrence of
`Bad<Float>` therefore counted as an already-proved `Bad`; a forbidden `Float` field
could be skipped and `Hash` accepted.

A guard keyed by the full instantiated type is not a root fix: a legal growing recursion
such as `Tree<List<T>>` may never repeat the same instantiation. The finite solution is a
greatest fixed point over each generic declaration's trait requirements, expressed as a
formula over its parameters. Tests must prove both halves:

- a transformed recursive argument that reaches a non-hashable component is rejected;
- lawful growing polymorphic recursion still terminates and derives the trait.

### R04. Float's `Ord` and `Eq` disagreed — resolved by ADR-0069

At the audited checkpoint, [value.rs](../../../crates/wizc/src/interp/value.rs) used numeric
`f64` equality, so `-0.0 == 0.0`, while its total-order key placed `-0.0` below `0.0`.
[spec chapter 10](../../spec/10-traits.md) says `Ord` implies `Eq`.

Consequently a generic ordered value may compare non-equal while being equal. Aggregate
ordering, stable sorting, `min`, and `max` inherit the inconsistency.

This is confirmed, but its correction is a language decision rather than a silent code
fix. The two coherent choices are:

- numeric finite order, where both zeros compare equal; or
- bit/IEEE-total equality, where signed zeros are unequal.

The equality rule and ordinary numerical expectations favored the first. ADR-0069 now
selects finite numeric order, removes the total-order key, and aligns scalar and every
ordered aggregate branch. Pairwise finite-bit-class unit tests, signed-zero aggregate
tests, stable sorting, first-on-tie `min`/`max`, and both-backend regressions hold the law.

### R05. Fixture whitespace and the repository gate disagreed

Four extracted fixtures intentionally preserve trailing cursor padding or a blank
inter-item separator. A universal `git diff --check` therefore rejected the committed
tranche even though removing those bytes would weaken the tests.

The narrow correction is file-specific `.gitattributes` whitespace policy. The
exception names the exact fixtures; it does not disable whitespace checks for Wizzy
sources generally.

### R06. Range slicing was syntax-dispatched instead of value-dispatched

ADR-0051 made `Range` an ordinary value, but the checker and both evaluators still asked
whether the index AST node was literally `ExprKind::Range`. `xs[1..3]` worked while a
bound, returned, or stored Range was treated as an `Int` index. The same split reached
assignment, nested write-back, and inout projection.

The correction dispatches from the inferred index type, records one `IndexKind`, and carries
the evaluated Range value through the evaluator and VM projectors. Tests cover named,
returned, stored, literal-map-key, inclusive, empty, backwards, read, assignment, nested,
and inout cases on both backends. `List.slice(range)` delegates to that one bracket
primitive rather than introducing a second slice mechanism.

The first attempted continuation also extended String brackets, contradicting the newer
ADR-0057. That was rejected during review. String brackets are now a one-release migration
error; `slice(range)` counts Unicode code points, `byte_slice(range)` names UTF-8 bytes and
traps at split boundaries, `byte_count()` exposes encoded length, and every old
`String.len()` spelling is refused under ADR-0063 before `len` acquires its new meaning.
Bracket assignment has its own diagnostic: the named slice functions return values and are
not false replacements for a writable String position.

### R07. Callable-field fixes could destroy source trivia

The original `ambiguous-call` function fix replaced the source from the receiver's end to
the first argument. On multiline calls that span contained comments, labels, `&`, and
layout, so a machine-applicable fix could delete program text or change which candidate
was viable.

The lowered AST now retains the exact access-token and opening-parenthesis spans. Fixes edit
only punctuation and the method name, preserving all intervening trivia. A declaration-only
shape pass accounts for receiver position, arity, defaults, labels, duplicates, and
`inout` before calling a field/UFCS collision ambiguous.

One boundary remains: argument types and receiver mutability are not checked in a reversible
inference snapshot. Two syntactically viable interpretations can therefore still produce a
false `ambiguous-call` when only one accepts the argument types, or when an inout UFCS
receiver is not a mutable place. This is recorded rather than hidden behind a stateful probe
whose diagnostics or unification changes cannot be rewound completely.

### R08. Deep Map and Set keys consumed the host stack

`MapKey` was a recursive Rust enum. Converting, cloning, comparing, ordering, hashing,
rendering, reconstructing, or destroying a deeply nested legal key recursively walked the
host stack; a 200,000-level List key could terminate the process before a Wizzy panic or
diagnostic existed.

[key.rs](../../../crates/wizc/src/interp/key.rs) now stores key nodes in a flat shared arena
and refers to children by index. Conversion, equality, order, hash, rendering, and
reconstruction use explicit worklists. Map and Set keys retain canonical order for
equality/hash and insertion order for reconstruction. A 25,000-level regression runs on a
512 KiB stack and covers independent conversion, hash, order, Map/Set operations,
rendering, reconstruction, and flat key cleanup; the original 200,000-level repro now
finishes.

A second review found a flat-representation retention hazard: a tiny nested Map or Set key
reconstructed into an observable `Value` initially shared the arena of its arbitrarily large
parent key. Reconstructed subkeys now compact only their reachable nodes into independent
arenas. The regression retains a tiny nested collection beside 10,000 unrelated nodes and
checks that its key arena contains only the tiny subtree.

This does not repair ordinary `Value` destruction. Dropping a uniquely owned 25,000-level
recursive List value still exceeds a 512 KiB stack. That needs a separate representation
checkpoint with iterative container destruction; manually dismantling a test value, leaking
it, or increasing the thread stack is not the language mechanism promised by ADR-0018.

### R09. Percent formatting could print a non-finite value

Formatting a finite Float with `%` multiplied the host `f64` by `100.0`; a large finite
input therefore rendered as `inf%`, even though infinity is not a Wizzy Float. Percent now
shifts the decimal representation for display and rounds fixed precision before the shift,
never constructing a non-finite Float. Tests cover the largest finite value, the smallest
subnormal, negative zero, exponent thresholds, precision, signs, width, zero padding,
grouping, and backend parity. Exponent forms are also protected from comma insertion.

### R10. Fixture policy could be bypassed by ordinary Rust syntax

The embedded-program gate skipped raw Rust strings, and the fixture-reachability gate used
substring search. A Wizzy program could therefore hide in `r#"..."#`, while a comment or
dead string containing `include_str!(...)` could make an orphan fixture appear reachable.

The gate now lexes raw and escaped Rust strings for embedded programs and recognizes actual
`include_str!` invocations outside comments, strings, and character literals. It checks the
decoded value rather than prefiltering only literal newlines and `\n`, so `\r`, `\x0a`, and
`\u{A}` cannot bypass it. Included paths are decoded, resolved relative to the Rust source,
canonicalized, and exact-matched. Its tests include raw Windows paths and adversarial fake
references without embedding a program that defeats the gate being tested.

### R11. Bitwise diagnostics advertised an API that did not exist

ADR-0056 assigned bitwise work to `bit_and`, `bit_or`, `bit_xor`, `bit_not`, `shl`, and
`shr` before any existed. The interim diagnostics stated that honestly. ADR-0073 now fixes
the observable 64-bit pattern, arithmetic right shift, truncating left shift, and exact
invalid-count panic. The six pure functions are implemented in the shared host path, and
lexer, parser, and `wzi explain` diagnostics can point to usable replacements.

### R12. Signature trait legality depended on declaration order

Signature lowering validated Map keys, Set elements, and nominal generic bounds while it
was still populating nominal fields. A forward reference therefore saw an empty body:
`Map<Later, Int>` before `struct Later { value: Float }` was accepted, while the same two
declarations in reverse order correctly produced `map-key-type`.

Signature lowering now records typed trait obligations with their spans, generic bounds,
and names. Only after every module's signatures and nominal bodies are populated does the
checker discharge those obligations through the ordinary trait solver. Local/body type
checking remains immediate. Exact-diagnostic tests cover forward and reverse declarations,
Map, Set, generic bounds, imported nominals, and both module orders.

### R13. A parallel integration test could delete another test's input

Two `wzi serve` tests used the same fixed temporary project directory. Under the real
`--all-targets` parallel run, one could remove `main.wzi` after the other had constructed its
request but before the server opened it. Project paths now include the test-process ID and a
per-process atomic sequence, so cleanup has one owner. This was repaired after the first
full CI-style gate reproduced the race; simply rerunning the test was not accepted as a fix.

### R14. New diagnostics contained mojibake

Three new migration and ambiguity messages contained a UTF-8 em dash decoded into the
literal code-point sequence `U+00E2 U+20AC U+201D`; a nearby checker comment had the
analogous corrupted arrow.
Substring assertions still passed because they ignored the damaged separator. The source
now contains valid Unicode, the repository-wide known-mojibake scan is clean, and the
affected tests assert the complete migration messages or the exact ambiguity suffix.

## Confirmed normative contradictions

These need reconciliation, but not an improvised implementation before their dependency
decisions.

### Effects and authority name different models

- ADR-0023 describes internal sets of capability values.
- ADR-0037 limits visible `uses` to ambient authority.
- the formal core uses capability kinds;
- the compiler currently interns textual effect paths.

The distinction between authority disclosure, observable state/suspension, referential
purity, and query eligibility is not consistently specified. The planned
`debug.trace` exemption makes the completeness claim directly false: observable tracing
cannot be semantically effect-free merely because diagnostics fold it in presentation.

### Channel resources cannot be composed as recorded

ADR-0031 returns `Sender<T>` and `Receiver<T>` in a tuple, lets `split` produce many
senders, and transfers endpoints into spawned work. The resource rules simultaneously
forbid resources in tuples, collections, tasks, channels, and closure captures. The
current compiler and spec still expose one copyable `Channel<T>`.

Linearity can establish ownership and leak properties. It does not by itself establish
protocol fidelity or deadlock freedom. Endpoint composition and the actual liveness
guarantee need one coherent record before implementation claims are restored.

### The reserved ledger conflicts with accepted future syntax

ADR-0036 uses `where` for refinements and ADR-0018 names `@nosuspend`; ADR-0056 shuts
`where` and `@` permanently. This requires explicit supersession. Editing the newest
prose to look consistent would conceal the conflict rather than decide it.

### The formal core is not yet a complete calculus

The formal documents claim a stronger completion state than their rules provide. Surface
elaboration is still a sketch, and concurrency, cancellation, resource cleanup, capture
transfer, and marked unknown effects do not all have complete dynamics. The correct
evidence class remains “not yet specified” until those judgments and transitions exist.

### List slice representation — resolved by the safe-Rust checkpoint

The audited checkpoint still copied every List slice despite ADR-0018 and spec chapter 3.
The later Stage B correction replaced that representation everywhere with `WzList` shared
storage windows. Slicing is O(1), mutation detaches only the visible window, and evaluator,
VM, nested write-back, equality, ordering, rendering, and key reconstruction use the same
representation. The post-audit disposition above records the exact held claim and the
remaining final-engine work.

### The compiler relies on oversized host stacks

`wizc::on_big_stack` runs compiler work on a 256 MiB thread; several integration harnesses
use 64–512 MiB stacks. That masks recursive parser/checker/formatter/evaluator paths and is
not enforced when an editor or embedder calls the library directly.

This is distinct from the VM's closed **host-stack edge**: that term names a Rust builtin
calling back into guest code, which no builtin does now. Guest frames remain explicit VM
data. The debt here is recursive compiler, library, value-operation, and destruction work
whose safety currently depends on a frontend choosing an oversized native thread.

The parser's deliberate nesting limit is separate from unbounded legal runtime values.
Keep the limit and its recovery diagnostic, but replace recursive passes and destruction
with explicit worklists before removing the wrapper. Lowering the allocation without that
work would merely move the process abort to a different input depth.

Two unbounded evaluator edges are now closed. Constant dependency discovery, cycle
traversal, and reachable planning are iterative; the tree-walker consumes that plan, and
the VM evaluates initializers as ordinary data frames rather than nested host runs.
Tree-walker expressions, statements, loops, places, cleanup calls, and guest calls now run
on one explicit continuation and call-frame machine. Twenty-thousand-node constant DAG,
cycle, wide-initializer, and shared-failure regressions run on a 1 MiB stack; alternating
named-function and closure calls also reach the shared 4,000-frame language boundary on a
1 MiB stack, then agree byte-for-byte with the VM's overflow panic. Pattern binding and
projected value updates retain only parser-bounded syntax recursion. Syntax-shaped compiler
walks and the other library/value debts above remain, so this does not justify retiring
`on_big_stack` yet.

## Accepted work unfinished at the audited checkpoint

The rewritten handoff lost this ledger. Foundation review does not repeal accepted work.
After that recovery worktree, at least these accepted records still required
implementation, completion, or a prerequisite law decision:

| ADR | Remaining work |
| --- | --- |
| 0018 | final-engine pointer-reversal drop, deferred-free budgeting, raw headers, RC insertion/elision, and reuse; the safe-Rust iterative-drop and List-window checkpoint is held above |
| 0046 | irrefutable parameter binder patterns and stable call-label semantics |
| 0048 | `sort_by_key`, its failure/evaluation contract, and the accepted ordering wrapper |
| 0049 | type-complete and mutable-place-complete callable-field/UFCS viability |
| 0050 | construction shorthand and bare-variant resolution |
| 0052 | mandatory import aliases plus migration diagnostics |
| 0055 | naming grammar/checks and cross-file rename mechanics |
| 0056 | named Int bitwise functions, after shift and overflow laws are recorded |
| 0062 | bootstrap functions, `proc` effect, and simulated capabilities |
| 0068 | graded problem catalogue and recorded complexity evidence |

Later checkpoints completed ADRs 0046, 0049, 0052, 0056, and 0068. ADR-0077 settled the
remaining evaluation and failure law for ADR-0048 while leaving its implementation open.
The current remainder and dependency order are in the syntax-lock handoff.

At the audited checkpoint, normative drift exposed the incompleteness:

- spec chapter 3 still describes the pre-ADR-0050 construction surface;
- chapter 5 does not specify ADR-0046 parameter patterns;
- chapter 9 permits bare imports;
- chapter 11 and the implementation still use `Channel<T>`;
- versioned examples still contain bare imports.

The prelude itself also lacks a generated, normative inventory. Syntax examples must not
silently invent helper names while that surface is unspecified.

## Corrections to the interrupted handoff

Several statements in the handoff were too strong or were proposals presented like direct
repairs.

- The ADR-0063 String migration is not impossible without editions. It can reject every
  ambiguous `String.len()` for one release and require an explicit spelling before
  re-enabling the name. The current correction implements that recorded transition rather
  than silently changing existing calls.
- Capability manifests already carry an `unsound` flag when unresolved calls may hide
  effects. The formal mark rule still under-reports unknown authority, but the runtime
  manifest implementation does not silently claim certainty.
- ADR-0034 already distinguishes a declared public ceiling from inferred actual use.
  Definition-hash inputs are a separate contract, not evidence that this distinction is
  absent.
- `Show` promises a text form, not source round-tripping for every value. Current
  Set/Deque rendering may be poor interface design, but changing it needs examples and an
  API decision.
- ADR-0037 and spec chapter 8 already carry the ADR-0064 tag-protocol correction.
- Map/Set removal is currently linear and their internals duplicate an ordered-hash job,
  but no accepted worst-case removal contract was found. Correct the explicit Deque
  contract to amortized time first; require a contract and benchmark before prescribing a
  tombstone table implementation.

The handoff also reopened accepted choices without satisfying their revisit clauses.
Traits, `Desc`, raw strings, String/code-point APIs, naming, import aliases, boolean
operators, constructor shorthand, component-only interop, `fip`, and standard-library
size all need the new program, prototype, or measurement named by their governing ADR.
An alternative that reads attractively is not new evidence.

## Complexity evidence corrections

ADR-0067 and ADR-0068 contained three false premises:

- BFS with a List and monotonically increasing head index remains O(V+E); its drawbacks
  are retained storage and the wrong abstraction, not quadratic time.
- A binary heap can be implemented over List with logarithmic push/pop; absence from the
  prelude does not make the bound inexpressible.
- Set union/intersection/difference were expressible with Map and loops, though verbose
  and semantically indirect.

The records now carry explicit evidence corrections and no longer repeat the false premises
in their operative reasoning. These corrections do not remove Set or Deque, and they do not
answer whether Heap belongs in the prelude. They require the evidence process to distinguish:

1. the asymptotic bound cannot be expressed;
2. users can implement the needed structure;
3. frequency, error rate, and trusted implementation weight justify a standard type.

## Verification of the recovery checkpoint

On 2026-08-26 the current, uncommitted recovery worktree passed:

- `cargo fmt --all` and `cargo fmt --all -- --check`;
- `cargo clippy --all-targets -- -D warnings`;
- `cargo test --all-targets` and `cargo test --doc`;
- `cargo test --release --all-targets` and `cargo build --release`;
- release-CLI `check --deny-warnings` for all 17 v0.1 and v0.2 examples;
- release-CLI `fmt --check examples/v0.1 examples/v0.2`;
- the deliberately ignored long differential soak; and
- `git diff --check` and a final worktree inventory.

The debug and release all-target suites were rerun after the final diagnostic-encoding
repair. An independent post-fix review found no additional confirmed defect in the current
diff. This is verification of a coherent worktree, not a commit and not evidence that the
explicitly recorded foundation debt is complete.

## Safe continuation order

1. Keep recovered implementation facts separate from the ledger's nonnormative design
   hypotheses, and keep the AI-era plan as a separate queued investigation.
2. Keep the verified current recovery worktree coherent as one uncommitted checkpoint. Do
   not mix the next representation mechanism into its direct invariant, Range/String,
   deep-key, percent, callable-source, diagnostic, or fixture-policy repairs.
3. **Held after this audit:** the safe-Rust `Value`/`Heap` checkpoint now provides
   stack-safe acyclic destruction and shared-window/COW List slices. Do not mistake it for
   the final VM memory engine or for a solution to reference-semantic channel cycles.
4. Replace recursive compiler/library paths with bounded or iterative worklists before
   retiring `on_big_stack`; preserve the parser's deliberate language nesting limit.
5. **Held after this audit:** ADR-0069 supersedes the conflicting Float order clauses;
   equality, order, stable sorting, and `min`/`max` now share one tested law.
6. Complete callable/UFCS viability with reversible type and mutable-place checking before
   treating every declaration-shape collision as a true ambiguity. This subsequently
   landed under ADR-0070.
7. Restore the exact accepted implementation queue and migrate the acceptance corpus with
   each corresponding mechanism. Later tranches completed the items named above; the live
   remainder moved to the syntax-lock handoff.
8. Turn redesign hypotheses into programs, prototypes, or benchmarks that satisfy their
   current ADRs' revisit clauses.
9. Reconcile effects, resources, capabilities, and liveness before extending those
   subsystems.

Every checkpoint still runs `cargo fmt --all`,
`cargo clippy --all-targets -- -D warnings`, debug and release test suites, doc tests,
the relevant ignored differential soak, corpus checks, and fixture-aware
`git diff --check`.
