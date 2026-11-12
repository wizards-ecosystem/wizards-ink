# Compiler architecture

The compiler is one library built as a database of memoized queries, so the command line,
an editor, and an agent all ask the same engine the same questions.

Source becomes a lossless tree, then a typed IR that keeps types, effects, ownership, and
concurrency facts, then a register program that the bytecode VM, the native tier, and the
portable image consume. This page names what each level must preserve and what each pass
may change, and says which parts are built and which are designed.

Decision: [ADR-0011](../decisions/0011-interpreter-before-vm.md),
[ADR-0001](../decisions/0001-rust-stage0.md),
[ADR-0086](../decisions/0086-native-execution-holds-the-performance-gate.md), and
[ADR-0107](../decisions/0107-native-optimization-follows-pointwise-proofs-and-ownership.md).
The serialized WIR-L boundary is specified separately in
[portable-bytecode.md](portable-bytecode.md).

## Pipeline and IR levels

```text
.wzi source
   ↓ lexer / parser (error-tolerant)
AST (concrete enough for wzi fmt; loses nothing)
   ↓ name resolution, type + effect checking
WIR-H   high-level typed IR: generics, effects, capabilities, ownership facts,
        pattern matches, structured concurrency, nothing semantic erased
   ↓ lowering: monomorphization (ahead-of-time backends only; none is built),
     match compilation, RC insertion + elision + reuse, explicit suspension points
WIR-M   mid-level: explicit control flow, resolved memory decisions
   ↓
WIR-L   low-level: bytecode, the portable image, Cranelift input
```

The three names are semantic levels, not three separate framework implementations. In
the tree, WIR-H is the checked arena AST with its type, capture-summary and ownership
side tables; WIR-M is the register `Program`/`Op` representation of
`crates/wizc/src/vm/code.rs` after the ownership pass in `vm/memory.rs`; WIR-L is what
leaves that representation for the VM, the portable image, or Cranelift. This page says
what each level must preserve; [STATUS.md](../../STATUS.md) says what each implements
today. Generic bodies stay type-erased today, so none of the built backends monomorphizes,
and a WebAssembly input to WIR-L is [designed and not built](#wasm-components-run-wasm-is-not-emitted).

### Standard sources

The compiler carries a table of standard sources: the prelude, `std.json`, `std.crypto` and `std.http`, each a
Wizzy file embedded in the compiler (`crates/wizc/src/standard.rs`). A module the table
supplies is marked as standard where it enters the incremental database, and the mark is
set only from the table, so a host path or a module's name cannot claim it. The loader
appends the prelude to every program, and then each standard module a loaded module
imports, once; from there the source is lexed, parsed, lowered, checked and run exactly as
a project file is, under the same query identity, budgets and cancellation. `import
std.json` resolves to the module the loader added, never to a project module.

`std.json` is ordinary library source: the parser, the writer, escaping and path-aware
errors are Wizzy, and its codecs for the standard types are conformances to its own
interface `Json` ([ADR-0159](../decisions/0159-json-preserves-optional-states.md)). Its
requirements are callable only inside `std.json`, two of them dispatch on the bound in
scope rather than on a receiver (`decode` and `emits_null`, which says whether a codec
can write `null`), and its conformance functions are reached only through their
conformances, never by name.

Lowering generates the codec of every struct and enum that is not a resource or opaque,
in a module that imports `std.json`; a module without the import lowers no codec source
and its bill is unchanged:
Wizzy source text for a `conform Type to json.Json` block, built from the declaration and
lowered by the ordinary lexer, parser and lowering after the written items. The generated
text sits in a region after the module's own text, so each derived node has a span of its
own; `ast::Module::derived` records where it starts, tools read `written_items()`, and
a runtime trace shows a derived span at the declaration it came from. The derived bodies
reach `std.json` only by dot calls on values of its types, resolved where those types are
declared, so they need no import and nothing the module declares can stand in for them.
After signatures are lowered, the world registers a type's block only when the program
imports `std.json` and every field and payload of the type has a codec with the type's
parameters bounded by `Json`; a type that refers to itself holds unless something else
refuses it. The derived functions take their signatures from the requirements, and their
identity and reuse read the declaration's text, so editing a declaration re-derives and
re-checks its codec. A derived call is an ordinary call through the existing interface
dictionaries on the tree walker, the VM and the native tier; there is no reflection and no
encoding setting. This boundary is also how a later compiler written in Wizzy can load
its own library.

### Ownership declarations

Each WIR-M body declares its parameters' passing modes and ownership classes and its
captures' storage and ownership classes. Structural validation checks capture arity
and storage, exact callee `inout` writebacks, and initialized `inout` parameters at
return. Builtin modes must agree with the checker's canonical signatures. Before a
REPL candidate is published, its retained closure-site declarations must agree with
the last successful program. These declaration checks are `implemented` and `tested`
in [the WIR-M record](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/wirm-plans-2026-09-22.md#2026-10-07-ownership-declarations-migration-step-2).

Explicit operands distinguish copying, borrowing and moving a selected place. The
independently authored ownership validator derives live owners, moved paths, index
vacancies and call-delivery state from those operations before and after ownership
optimization. This analysis is `implemented`; reviewed source controls are `tested`,
and the focused validator family passes 145 tests, including 53 independent ownership
controls. The corrected original corpus, codec, runtime-counter and compiler-cost results are
`tested` in [the final semantic-oracle record](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/semantic-oracles-2026-09-05.md#2026-10-09-corrected-stage-5-corpus-and-measured-costs).
Pointwise ownership classes remain trusted typed facts. Cleanup order remains the
checker's reverse lexical order, tested by ordered runtime traces; the validator
compares sets and moved paths, not order.

[ADR-0153](../decisions/0153-dictionary-calls-declare-their-erased-ownership-abi.md)
specifies an explicit dictionary-call declaration for interface dispatch. It pairs one
concrete function with the requirement's parameter modes and ownership classes in the
generic caller's context. Those classes remain trusted typed facts; the validator checks
actual transfers against them without downgrading caller ownership. Ordinary direct
function calls retain their existing compatibility rule. This declaration is `implemented`
with [focused tests](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/wirm-plans-2026-09-22.md#2026-10-09-erased-dictionary-call-controls);
the coupled stage-5 corpus, runtime and measured declaration costs are `tested`
in [the final semantic-oracle record](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/semantic-oracles-2026-09-05.md#2026-10-09-corrected-stage-5-corpus-and-measured-costs).

An instruction inserted by the ownership pass must carry the cleanup plan for the
continuation it enters. In particular, an inserted `Release` after a successful call
must include restored `inout` destinations and any published linear result. This is
`specified` by [ADR-0152](../decisions/0152-inserted-instructions-use-continuation-ownership.md)
and `implemented` in release insertion, with `tested` runtime controls in
[the WIR-M record](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/wirm-plans-2026-09-22.md). Its independent validator
is adopted for migration step 5 with the corrected coupled controls and
[measured-cost evidence](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/semantic-oracles-2026-09-05.md#2026-10-09-corrected-stage-5-corpus-and-measured-costs), `tested`.

### Backends and what each level keeps

The levels keep semantic information until the tools that need it have read it, the point
of MLIR's multi-level design: diagnostics, `wzi effects`, `wzi capabilities` and the query
service read WIR-H, and `wzi explain-memory` reads the compiled WIR-M code.

Two engines have separate jobs ([ADR-0180](../decisions/0180-two-engines-with-separate-jobs.md)). The bytecode VM runs `wzi run`, `wzi test` and the
REPL. Native code will be ahead of time: `wzi build` is to produce a standalone executable
through the Cranelift lowering, which is [G-109](../../ROADMAP.md#v04-self-hosting-m4) and
not built, so `wzi run` stays at VM speed until it lands and `wzi build` emits the
[portable image](portable-bytecode.md) today. Two more executors exist and neither is part
of the product. The hot-region native tier, the current form of that lowering, compiles
regions inside a VM run and is reachable only from tests and from the benchmark and
allocation runners that link the library. The tree walker interprets the typed AST as a
test-only reference, in-process, until the independent Core references cover what it
checks. A WebAssembly backend is designed and not built, and LLVM is not planned.

**A supported semantic surface never depends on the backend**: the spec plus decided
designs define one meaning, and each backend must implement it or refuse the unsupported
program explicitly. The shared non-concurrent corpus and semantics probes run in-process
on the VM and the tree walker and require byte-identical output, panic text and stack trace
included. VM-only concurrency cases instead require the tree walker's named refusal and successful VM
execution.

The tree walker tracks the non-concurrent language as it grows: fixed-width numerics and
`Bytes` run on it (`crates/wizc/src/interp/builtins/bytes.rs`). It has no scheduler, so a
program that reaches `spawn`, `scope`, `join` or a channel operation stops with the panic
"structured concurrency needs the bytecode VM"; making a channel with no
`spawn` is enough.
The gate reads that refusal and checks the VM ran the
program, so the comparison covers everything both backends implement and skips nothing
silently.
Both backends keep guest call frames as data. The tree walker drives the typed AST with
its own explicit continuation machine; it does not borrow the VM's bytecode or native
stack. The [G-027 implementation](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/guest-depth-runtime-2026-09-05.md)
implements the declared per-task budget and the typed resource-limit outcome (FD-08 in
[interactions.md](interactions.md)) of
[ADR-0137](../decisions/0137-call-depth-is-a-declared-execution-budget.md);
[STATUS.md](../../STATUS.md) states what holds today.
Its execution machinery is independent, but it shares parsing, lowering,
checking and primitive implementations with the VM. Backend agreement alone therefore
does not establish a semantic law; G-023 requires expectations derived independently
from the Core rules and spec beside that comparison.
Two language rules remove common sources of backend disagreement, both `specified` in
[spec/03](../spec/03-types.md): Map iteration is insertion-ordered, and every backend traps
before Float arithmetic can produce a non-finite value.

G-027's shared admission owner tracks semantic call permits independently of diagnostic
traces and register frames. The native lowering keeps one heap-continuation driver, the
call trampoline, for both VM-hosted and standalone native execution: a call request names a
target, argument owner, source site and caller continuation; admission precedes body
execution and return resumes that continuation. A call between compiled bodies runs
directly when it can. Each direct body also has a direct entry that takes its arguments and
returns its result in machine registers, and a call site whose remaining allowance admits
the call, whose fuel outlasts the call's entry charge, and whose destination owns nothing
calls that entry with its admission counted inline. The producer never lets machine guest
calls grow the host stack without bound or past the thread's own stack. Each entry into
compiled code sets a stack floor at the higher of 256 KiB below the entry and the thread's
lowest address, as the platform reports it, plus a reserve: 32 KiB for the guard, a stated
64 KiB for the runtime helpers a direct frame calls, and the largest direct-entry frame the
compiler emitted. A call site whose stack pointer has reached the floor takes the
trampoline, which returns to the entry's caller before it enters the callee. A body whose
direct frame exceeds 64 KiB is never direct, and a thread without room for the reserve,
whose bounds the platform does not report, or whose stack pointer lies outside them, as on a
fiber, makes no direct call. So one entry's machine
calls use at most the budget, plus one direct frame, plus the deepest helper that frame
calls, and never come nearer the thread's low bound than the guard; Cranelift probes every
frame larger than a guard page. Any other call, and any call deeper than the 256 register
windows one entry has, also goes to the trampoline. When a directly called
body leaves compiled code, to yield, fall back to the VM, trap, request a call, or hand an
instruction that needs the state's own register window to its resumable entry, each caller
on the way out copies its register window into the state as a trampoline frame and the
trampoline gives every such frame the permit its inline admission counted, so the
continuation resumes exactly where it stopped, with the same permits. Guarded-return
summaries admit and release their call inline on the same conditions. Ordinary
arithmetic/loops remain native. VM fallback transfers live values, cleanup and permits
without replay or recharge. Unsupported semantic operations remain explicit eligibility
refusals. The stack floor and the window count are representation guards, never the
declared limit
([ADR-0137](../decisions/0137-call-depth-is-a-declared-execution-budget.md)). Its
continuation controls, independent transition reference and portable countdown retain
separate evidence scopes in the runtime record; the direct path's controls are `tested` in
`crates/wizc/tests/native_direct_calls.rs`
([native cost record](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/native-cost-2026-09-27.md)).
Larger host stacks or silently routing every call through VM do not implement this contract.

Backend specifics decided by the research pass ([research/runtime.md](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/runtime.md)):

**The VM is register-based.** It follows the wasmi and Lua 5 design; the VM Showdown study
reports about 46% fewer executed instructions than stack designs (`cited` in
[research/runtime.md](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/runtime.md), not reproduced here). Frames are
function-local register windows on a contiguous per-task value stack. Opcodes are
**specialized by static type at compile time** (`AddInt`), with no inline caches and no
NaN-boxing, which serve dynamic languages. Dispatch is a structured loop over a `match`;
tail-call dispatch behind the same handler interface waits for Rust's `become` to
stabilize. VM generics execute **type-erased**, and a call through an interface bound goes
through a dictionary ([ADR-0153](../decisions/0153-dictionary-calls-declare-their-erased-ownership-abi.md)).
Monomorphization is left to an ahead-of-time backend, and none exists.

**Green tasks are plain data.** Guest frames live on heap-allocated VM stacks, and a
context switch is three vector swaps (frames, registers, value stack) back into the
scheduler loop, with no assembly. Every blocking instruction is written to be
**restartable**: parking rewinds the program counter by one, so a wake-up needs no resume
point and a spurious one costs nothing. There is no host-stack edge left: the higher-order
library functions are Wizzy source in the prelude, so nothing calls back from Rust into a
guest body. A native stackful coroutine would be needed only at a host-reentrancy edge, and
none exists. Scheduler slots are **recycled**: a `Task<T>` handle owns the answer, so a
retiring task's slot goes back on a free list, and slot storage follows peak live tasks
rather than total spawns, `tested` in `crates/wizc/src/vm/exec/tests/tasks.rs`. Channels are reference-counted like any other value.

**Cranelift's division of labor.** It contributes register allocation and local
optimization only; every ownership-aware transform, meaning RC insertion and elision, borrow
inference, drop specialization, and drop-guided reuse, happens in **WIR-M before
lowering** (as Perceus does in Koka). This is also what keeps RC behavior identical
across backends.

**Native facts are pointwise.** WIR-M carries an optional scalar representation for
each instruction result, kept aligned through memory rewrites; a reused register's
later type never proves an earlier producer. The scalar representations are `Int`,
`Float`, `Bool`, unit, each fixed-width integer of at most 64 bits as one sign- or
zero-extended word, and the raw floats as their bits; a 128-bit integer is an object,
so its arithmetic runs on the VM. A fixed-width result outside its domain, a zero
divisor, or a shift count outside the width returns that instruction to the VM, which
reports the panic with its domain, and a raw float `%` stays on the VM because
Cranelift has no remainder instruction ([ADR-0134](../decisions/0134-systems-numerics-and-bytes-are-ordinary-types.md)). Direct tree-field caching requires a
transitive read-only proof. Tree aggregates use state-local append-only arenas, while a
compiled program may retain one cleared high-water buffer only after the last handle to
its former storage dies. Native return exports parameter state before `inout` delivery,
and a taken place keeps its `Unit` writeback hole across tier exits. Specialized direct
frames never address root-register helpers: an unproved representation falls back before
mutation, explicit-window helpers validate the whole window, and the caller accepts only
a result tag consistent with the checked signature. Native borrows retain their exact
representation family. An exit publishes only the registers its instruction reads or
that may own a value, and a trap only those that may own a value. A loop carries across
its back edge only values it changes: its forward entries meet in a preheader, a resume
entry fixes the tag of every register it proves initialized with a known scalar kind,
and generated code drops each block parameter that one value reaches on every edge that
runs. Yielded direct frames preserve and later consume the exact call argument window,
reuse bounded snapshot storage, and abandon partial suspension transactionally. Compact
task slots retire at the final native handle, successful joins consume that handle, and
map capacity proofs remain geometrically bounded allocation hints. These proof and
ownership boundaries are executable invariants, not profile
assumptions
([ADR-0107](../decisions/0107-native-optimization-follows-pointwise-proofs-and-ownership.md)).

### Wasm components run; Wasm is not emitted

A `component` declaration runs a Wasm component under wasmtime 48 without WASI
([ADR-0196](../decisions/0196-a-component-is-instantiated-with-wizzy-callables-and-nothing-else.md)),
and nothing in the toolchain emits Wasm. The declaration is lowered, beside the codecs, into
ordinary Wizzy items that call three primitives (`component_instantiate`, `component_call`,
`component_close`), so linearity, effects and dot calls are the checker's. The VM runs a
primitive in `vm/exec/component.rs`: `foreign/component/values.rs` converts the values,
`world.rs` checks the artifact against the declaration (imports, exports, the asynchronous
canonical ABI), and `link.rs` runs the guest on a scoped thread of its own while the
program's thread answers each import by entering the handed callable through the dirty
entry, so the two stacks never mix and no `unsafe` is needed. The runtime is part of the
toolchain on every target but `wasm32`, where the primitives refuse.

Emitting Wasm is designed and not built. CI runs `cargo clippy` on `wizc` for
`wasm32-unknown-unknown`, which type-checks it and generates no code
([STATUS.md](../../STATUS.md)). The design is this. A VM compiled to Wasm would
run green tasks with no Wasm support at all, because their frames are data. A direct
ahead-of-time backend would gate on the stack-switching proposal, with Asyncify as
fallback. Both use linear-memory RC, never WasmGC. Emitted WASI components would carry WIT
worlds mirroring the capability manifest.

## Compiler queries

The CLI, editors, CI, static analyzers, and agents share one incremental query database
that the compiler owns
([ADR-0143](../decisions/0143-the-compiler-owns-its-incremental-state.md);
[research/syntax-tooling.md](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/syntax-tooling.md)):

- The incremental queries are not a crate: each source, module and program version is a
  record in a generational arena with fixed cells for its lex, parse, lower, analyze and
  check results
  ([ADR-0143](../decisions/0143-the-compiler-owns-its-incremental-state.md)).
- Parser: hand-written resilient recursive descent + Pratt (matklad's rust-analyzer recipe).
  For a request that completes, it yields a full tree with error nodes and does not panic:
  `tested` on the named inputs of `crates/wizc/tests/resilience.rs` and fuzzed nightly by
  `fuzz/fuzz_targets/parser.rs`, neither of which is a proof. An operation over budget,
  cancelled or unable to allocate publishes no tree ([pass contracts](#pass-contracts)).
- Query order: those cells run lex, parse, lower, analyze, check, and
  `Session::query_counts` counts each. Inside a check, a definition's body result depends
  on the outlines of what it reads, signatures without bodies, the Kentucky Mule split
  (`cited` in [research/syntax-tooling.md](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/syntax-tooling.md));
  [the checker boundary](#the-checker-boundary-and-its-decomposition) gives the reuse rules.
  Running a program is not a query: it is the [fallible transition](#execution-is-a-fallible-transition)
  below.
- The typed AST is a **flattened arena** (u32 indices, types in side tables: the
  design literature reports large interpreter speedups from that locality, and a
  postorder flattened AST is already half a bytecode; this repository retains no
  measurement of its own for that choice); environments are per-frame slot vectors
  resolved at check time, which is the VM's register model.
- One library crate; the `wzi` CLI, the line-delimited JSON query service, the LSP server, and
  an **MCP server** are thin frontends over one compiler query engine. Each protocol maps
  the operations it supports; their wire-level catalogues are not identical.

### The checker boundary and its decomposition

The program query reuses immutable inference results for constants, functions
and tests. Stable definition identities, resolved outlines and actual positive and
negative lookup dependencies decide whether an earlier result remains valid.
Metered assembly rebinds its expression, pattern, type and declaration identities,
source spans and every semantic table field into the current program. The checked
program and its retained results publish together through the existing session
transaction. This is `implemented` and `tested` in
[the spine record](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/compiler-owned-spine-2026-10-02.md#g-028-stage-2-consumed-inference-reuse-2026-10-07).
Per-definition linearity and cleanup results also reuse their actual immutable owners
when inference and consumed bindings remain valid. Their temporary layouts, cleanup
plans and diagnostics are rebound into the current program; this is `implemented`
and `tested` in the [linearity record](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/compiler-owned-spine-2026-10-02.md#2026-10-07-consumed-per-definition-linearity-results).
Effect analysis retains immutable results with validated semantic dependencies. Dirty recursive summary components
are solved together. The unifier shares canonical composite types while expanded
type size still obeys ADR-0121. These mechanisms are `implemented` and `tested` in
the [spine record](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/compiler-owned-spine-2026-10-02.md). The
[current compiler matrix](../../benchmarks/scale/RESULTS.md#2026-10-10-current-compiler-matrix)
is inside Tier A's values on the desktop, and the laptop reference machine is inside them at `80cf76c` ([candidate record](../../benchmarks/scale/RESULTS.md#candidate-80cf76c-on-the-laptop-reference-machine)); a current 1M-line measurement has yet to be reported. These values are information ([ADR-0176](../decisions/0176-performance-numbers-are-information-not-doors.md)).
[STATUS.md](../../STATUS.md) states the invalidation limit and
[G-028](../../ROADMAP.md#m1-foundation-repair-and-the-final-pre-baseline-surface) owns
the finer invalidation, read against the values
[benchmarks/scale/README.md](../../benchmarks/scale/README.md#thresholds) publishes.
The row requires semantic decomposition with these boundaries:

- stable definition identities that survive edits to unrelated definitions, so a result
  is keyed by what a definition is rather than by where it sits;
- an outline query per definition (signature, declared ceiling, public shape) that a
  consumer can depend on without depending on the body;
- immutable body-checking results whose dependency set names the summaries they read:
  callee types, and the capture, cleanup, suspension and other facet summaries of
  [effects.md](effects.md), so that a changed summary invalidates its consumers even when
  the ordinary return type is unchanged, and an implementation-only edit does not;
- strongly connected components for the analyses that reach a fixed point through
  recursion, so the members of a cycle are re-solved together as one component, and a
  component whose summary changed then invalidates its dependents exactly as any changed
  summary does;
- type interning where [ADR-0121](../decisions/0121-an-inferred-type-has-a-ceiling.md)
  names it;
- publication of every result through the transactional preparation, declared budgets
  and cancellation the session already has
  ([ADR-0102](../decisions/0102-editor-buffers-are-program-inputs.md)), so a refused or
  withdrawn candidate leaves the previous complete revision published.

Invalidation is sound before it is minimal: a reused result must equal what a fresh
batch check computes. `Session::query_counts` reports the existing frontend/program
queries; `Session::semantic_query_counts` reports actual semantic analysis executions
and validated reuses, including work later discarded. Recursive-solver observations
report actual component work. `inference_results_with_request`
returns identities of the real retained results. Those observations and comparisons
of complete diagnostics and summaries establish the reuse boundary; they do not
substitute for the row's latency and memory measurements.

Assembly retains immutable coordinate and identity-binding inputs. Reuse requires the
existing source/declaration-coordinate proof and the same retained World allocation;
request-local coordinate mappings stay private. Namespace dependencies similarly use
the actual live immutable World allocation to avoid reconstructing unchanged lookups.
Unbound, mismatched or expired anchors reconstruct them, and the full per-definition
version comparison remains in place. These paths are `implemented` and `tested` in
the [spine record](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/compiler-owned-spine-2026-10-02.md).

Initial declaration keys, version handles, lookup buckets and constant types share an
immutable catalogue only when the live World, exact coordinate allocation and complete
initial type vector match. Each request keeps its evaluated replacements and mapping
cache private; replacements leave the retained initial versions intact. Admission and
full payload retirement apply even when the catalogue is shared. These paths and their
failure, cancellation and panic controls are `tested` in the
[initial catalogue record](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/compiler-owned-spine-2026-10-02.md#2026-10-09-immutable-initial-catalog-facts).

Per-body projections record weak World and coordinate identities. When both allocations
are live and exactly match, they borrow the current request's identity bindings for that
request's lifetime. Full source and dependency validation still precedes reuse. Other
requests reconstruct the complete owned mapping, and public tables remain independently
owned. Borrowed carriers retire their bounded record; the request still retires its
bindings payload at the existing owner boundary. These paths and their budget refusal,
cancellation and panic controls are `tested` in the
[projection record](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/compiler-owned-spine-2026-10-02.md#2026-10-09-request-scoped-projection-bindings).

Each immutable stored inference, linearity and effect result captures
its complete normal-retirement bill during preparation. One producer mechanism admits the
scalar owner and derives the bill by walking the record's canonical owned fields before
the result can publish; the fields remain private after freezing. Repeated inspection
charges and polls the record and scalar instead of walking those immutable fields again.
Normal retirement still charges the complete payload for every owned occurrence,
including shared and nested diagnostic handles. This changes neither reuse validation nor
public table ownership. The producers, inspection, observation and actual retirement
boundaries are `tested` in the
[inference](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/compiler-budgets-2026-09-06.md#2026-10-09-immutable-inference-retirement-bill)
and [phase](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/compiler-budgets-2026-09-06.md#2026-10-09-immutable-phase-retirement-bills)
records. The retention soak and the nightly compiler-memory job qualify them at `80cf76c`
([declaration](../declarations/m1.md)).

The controlled retention query snapshots active and spare handles, releases state locks,
then counts semantic owners reachable from those immutable archives. It counts owned
occurrences rather than unique allocations, including weak
allocation identities. Each increment charges work, polls cancellation and checks
arithmetic; refused or panicking observations preserve the published roots. The
[owner observation controls](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/compiler-budgets-2026-09-06.md#2026-10-09-semantic-archive-owner-observations)
are `tested`; their ordinary plateau does not qualify the earlier soak for these new
owners or replace process resident-memory measurements.

Editor queries retain source-coordinate and expression/pattern interval indices.
Each semantic projection validates the complete public source snapshot, metadata and
phase identities before using an immutable borrowed view. Completion and rename prepare
isolated candidates on the session's database, retaining unchanged module inputs without
altering its published versions. Request-local source admission shares genuine immutable
owners after validation; full-value collision checks and source limits remain enforced.
These paths are `implemented` and `tested`; their full-source validation cost remains
inside the [current scale measurements](../../benchmarks/scale/RESULTS.md#2026-10-10-current-compiler-matrix),
alongside repeated edits, concurrent clients and process resident memory.

### Execution is a fallible transition

Execution is a checked step, not a convention between those queries and a backend.
Only a diagnostic-free check bound to the exact analyzed module order can compile or run;
the bound AST is available to clients only by immutable reference,
bytecode is privately tied to that check, and native code to that bytecode. Invalid entry
indices, stale units, and cross-program backend objects are structured preparation errors
([ADR-0100](../decisions/0100-only-bound-clean-programs-execute.md)).

### The query catalogue

The catalogue API uses the same engine as the CLI. `wzi serve` and `wzi mcp` serve it over
one dispatch table, and `wzi lsp` maps its supported editor operations into the same engine:

```text
open(file|root)                  edit(file, source)
diagnostics()                    sarif()
typeAt(position)                 expectedType(position)
allowedEffects(position)         symbols(position)
members(position)                hover(position)
definition(position)             effects()
holes()                          fits(position)
contextFor(position)             prefixTypability(position, revision)
rename(position, new_name)       format(file)
capabilities(file)               authorityTransition(file, source, positions, expectedRevision)
explain(code) / explained()
```

Open editor buffers are inputs to this database, not patches applied to an arbitrary
session. An edit transaction rebuilds every entry/project containing the file with all
open buffers overlaid, then publishes every replacement together. Closing a document
restores disk source without closing an independently open project; virtual-document URIs
remain opaque identities ([ADR-0102](../decisions/0102-editor-buffers-are-program-inputs.md)).
The LSP keeps exact client URI spellings as transport identities, validates URI components
and positions before querying, republishes every close-affected program, and negotiates
position/workspace-edit representations explicitly
([ADR-0109](../decisions/0109-editor-protocol-state-is-lossless-and-negotiated.md)).
The MCP frontend is dual-era: initialization-era clients retain their negotiated implicit
service, while modern `2026-07-28` requests are independently self-describing and name
compiler state with an explicit bounded workspace handle. Query parameter names, scalar
kinds, required/exclusive rules, discovery schemas, runtime validation, and the exhaustive
dispatcher come from one typed catalogue; the modern wrapper adds only workspace lifetime
([ADR-0110](../decisions/0110-tool-protocol-state-and-query-schemas-are-one-contract.md),
[ADR-0113](../decisions/0113-mcp-eras-and-application-state-are-explicit.md)).

`members` is what can follow a member or path access: public items after a module binding,
variants after a type qualifier, or accessible field/place continuations and
receiver-callable functions after a value. There are no methods in Wizzy, so this is not
a second namespace to maintain. Qualifier visibility, local/home/prelude shadowing,
generic substitutions and bounds, optional reads, and mutable `inout` places use the
checker's own laws one token early. A real access with no legal candidates remains an
empty member context rather than falling back to unrelated global symbols.

`possible_tokens(position)` is not built, for the reason below. `expectedType` answers
from the checker's own result, between tokens too on the recovered expression paths the
query API supports; a bare missing right-hand side still recovers as `Unit` before the
query layer and offers no `fits`, so not every incomplete parser state is a hole position.

A client asks what can legally appear at a position instead of guessing. From the
repository root, `wzi serve` takes one JSON request per line. For the `???` in
`examples/site/diagnostics/typed_hole.wzi`, inside `fn main() uses io`, with the file open:

```text
{"id":3,"method":"expectedType","params":{"file":"examples/site/diagnostics/typed_hole.wzi","line":5,"column":20}}
{"id":3,"ok":true,"result":{"expected_type":"Int"}}
{"id":4,"method":"allowedEffects","params":{"file":"examples/site/diagnostics/typed_hole.wzi","line":5,"column":20}}
{"id":4,"ok":true,"result":{"allowed_effects":["io"]}}
```

Query names are camelCase and answer fields are snake_case. `symbols` answers what is
nameable at the same position.

The priority order comes from
[research/syntax-tooling.md](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/syntax-tooling.md), which found that coding tools
mostly use a compiler through a generate, compile, read structured diagnostics, fix loop:
(1) `diagnostics` with fix-its, (2) `expectedType` and ranked hole fits, (3) the MCP server
exposing both, (4) `allowedEffects`, (5) `possible_tokens` **last**. The first four are
built. Logit masking only pays inside an inference server, so `possible_tokens` waits for a
completion/FIM integration. That record also asks for a machine-readable grammar; none is
published yet beyond the highlighting grammar `site/src/languages/wzi.tmLanguage.json`.

**Generation-time queries (committed in ADR-0023 decision 5, from the 2026 alignment
audit [research/alignment.md](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/archive/alignment.md)):** research from 2024 and
2025 (`cited`: type-constrained decoding at PLDI 2025, Hazel's typed holes for language
models at OOPSLA 2024 and its incremental typing at OOPSLA 2025) asks a compiler
*generation-time* questions as well as after-the-fact diagnostics. What ships today is the
inhabitation half: `expectedType` answers between tokens on recovered paths, `holes` and
`fits` rank candidates by type and by the enclosing authority budget, and
`contextFor` assembles the expected type, the scope, and the related definitions
([ADR-0029](../decisions/0029-marked-core.md)). The other half is
**prefix typability**: whether the bytes of a file before a position can still extend to
a well-typed program when only a suffix is appended and every other source stays fixed.
`prefixTypability` answers `possible` with a completion witness, `impossible` with a
negative argument, or `unknown` with the limit it met, for the admitted fragment that
[G-031](../../ROADMAP.md#m1-foundation-repair-and-the-final-pre-baseline-surface) fixes;
the [tooling page](tooling.md#prefix-typability) describes the answer. The decoding-side
queries that would consume it inside an inference loop stay set aside under ADR-0029
until Wizzy owns such a loop. The shipped queries are incremental on compiler-owned cells
under [ADR-0143](../decisions/0143-the-compiler-owns-its-incremental-state.md) and serve
structure editors and refactoring tools with the same API as coding tools.

**The context an answer is bound to.** `contextFor` returns the hole (its expected
type, the enclosing `uses` allowance, the symbols in scope and the ranked fits), the
enclosing signature, the related definitions, and the revision of the file it was
computed against ([ADR-0102](../decisions/0102-editor-buffers-are-program-inputs.md)).
It also carries four position facts, each with a `known` or `unknown` state and the
reason it stops: the capture provenance of the enclosing function's or test's authority,
read from its effect summary; the ownership of each linear binding in scope, as the
linear checker's own walk holds it when evaluation reaches the position (live, partially
moved, moved, moved on some paths, or borrowed through `inout`); the cleanup scope exit
owes each still-owned binding; and whether suspension is admissible there. A mark in the
program, or a hole that leaves the enclosing summary a lower bound, makes the affected
fact `unknown` rather than absent; a budget, cancellation or allocation refusal fails the
whole query with its typed outcome. These facts are `implemented` and `tested` by the
context projection's unit tests. A machine-prepared edit follows the editor's rule
rather than adding a second transaction: a candidate is prepared and checked against the
revision it was written for and either published atomically or dropped, `wzi fix`
already refuses a source that changed after it was analyzed, rename edits carry the
revision they were computed against, and a `prefixTypability` request naming a revision
the session has moved past is refused with `compiler-invalidated`, never answered
against the newer source. Compiling does not establish that a candidate does what was
intended; the
[evaluation shape](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/frontier-review-integration-2026-09-07.md#evaluation-shape-for-compiler-guided-tooling)
of the frontier integration record measures the two separately.

## Partial programs and typed holes

Editors and other tools work with incomplete programs. Following Hazel's marked-calculus
principle, **the checker produces a typed result for every parseable program**: an error
node gets an error type that unifies with everything, so a mistake does not repeat through
what uses it. That is `tested` for two shapes: a binding with an invalid annotation draws no
`cannot-infer` (`an_invalid_annotation_settles_its_binding` in `crates/wizc/tests/check.rs`),
and whatever a hole leaves unknown reports only the hole (`a_hole_never_cascades` in
`crates/wizc/tests/holes.rs`). `???` is a
first-class **typed hole**. This is `examples/site/diagnostics/typed_hole.wzi`:

```wzi
fn default_port(secure: Bool) -> Int {
    if secure { 443 } else { 80 }
}

fn main() uses io {
    let port: Int = ???
    print("port {port}")
}
```

`wzi check` reports the hole's type and accepts the program with a warning:

```text
warning[hole]: `???` here is Int
 --> examples/site/diagnostics/typed_hole.wzi:6:21
6 |     let port: Int = ???
  |                     ^^^
  = help: `wzi serve` and `wzi mcp` answer `fits` with what would go here

examples/site/diagnostics/typed_hole.wzi: ok
```

The `holes` query answers with one entry per hole: its location, the same type, the clause in
force, and candidates. Here `in_scope` and `fits` are cut to one entry each and `...` marks the
omissions:

```text
[{"at":{"file":"examples/site/diagnostics/typed_hole.wzi",...},
  "expected":"Int","allowed_effects":["io"],
  "in_scope":[...,{"name":"default_port","kind":"function","ty":"fn(Bool) -> Int",...},...],
  "fits":[{"text":"default_port(_)","kind":"refine","ty":"fn(Bool) -> Int",...},...]}]
```

Hole fits follow the design of GHC's typed holes (`cited`): expected type from
bidirectional checking, ranked candidates (exact match first, then refinement fits needing
≤2 arguments, capped), served as JSON by the `holes` and `fits` queries. Wizzy also filters
on authority: a candidate whose effects the enclosing `uses` clause does not allow **is not
a fit**, however well it types, so the ranking separates code that would compile from code
that would compile at this position. A function that still has a hole is exempt from clause
checking in both directions, because a clause describes a body and this body is not written
yet. *Executing* a hole panics with the type that belonged there ("reached a hole: `???`
here has to be Int"), identically on both backends, `tested` in
`crates/wizc/tests/holes.rs`; Hazel-style evaluation *around* holes is a research option for
later.

## Pass contracts

Every transformation between the levels above names, in one place, what it assumes,
what it must preserve, what it may change, how it refuses, and who holds its evidence.
The table is the contract
[G-023](../../ROADMAP.md#m1-foundation-repair-and-the-final-pre-baseline-surface)
checks passes against; the [oracle record](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/semantic-oracles-2026-09-05.md)
holds the current evidence for each boundary and its admitted subset, and this page does
not restate it. A structural check establishes a consistent representation, a finite
conformance model establishes agreement on its inputs, and a bounded translation check
establishes equivalence on its subset; none of the three is a proof, and none moves a
theorem out of `specified`. Every pass runs as a compiler operation under the declared
profile ([compiler-limits record](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/compiler-budgets-2026-09-06.md)), so beside
the refusal each row names, an operation that passes a limit, is cancelled, cannot
allocate or is invalidated stops with the typed `compiler-program-limit`,
`compiler-answer-limit`, `compiler-budget-exceeded`, `compiler-cancelled`,
`compiler-allocation-failed` or `compiler-invalidated` outcome and
publishes nothing, and a request above the profile's ceiling is refused with
`compiler-unsupported-limits` before any work. A typed stop is an operation outcome, not
a recovered program and not a semantic verdict, except that `compiler-program-limit` is that
limit's verdict on the sources under the profile ([ADR-0177](../decisions/0177-three-kinds-of-compiler-limit.md)).

| Pass | Preconditions | Preserved observations | Permitted changes | Refusal or fallback | Evidence owner |
| --- | --- | --- | --- | --- | --- |
| Source to lossless tree and arena AST | A source admitted under the declared compiler profile (`source_bytes` and the other limits); a request above the ceiling is refused with `compiler-unsupported-limits` before any work | For an operation that completes: the bytes reconstruct, and literal meaning and the surface evaluation order are preserved | Recoverable mistakes become diagnostics, error nodes and marks, including the parser's nesting limit and ADR-0121's type ceiling, each reported once | A recoverable mistake never stops the tree ([ADR-0029](../decisions/0029-marked-core.md)); an operation that passes a limit, is cancelled, cannot allocate or is invalidated stops with the typed `compiler-program-limit`, `compiler-answer-limit`, `compiler-budget-exceeded`, `compiler-cancelled`, `compiler-allocation-failed` or `compiler-invalidated` outcome and publishes no tree | G-023, with the formatter and reconstruction gates. Debug inspection of lexer partitions, lossless-tree structure and arena references before return is `implemented`; bounded success, corruption, refusal, cancellation and panic controls are `tested` in the [source-boundary record](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/semantic-oracles-2026-09-05.md#2026-10-09-source-and-arena-boundaries). Those checks establish structural consistency, not literal meaning or evaluation order; G-024 owns the typed stops |
| Checked program to WIR-M bytecode | A diagnostic-free check bound to the exact analyzed modules ([ADR-0100](../decisions/0100-only-bound-clean-programs-execute.md)) | Resolved calls, evaluation order, places and writebacks, ownership metadata, cleanup plans and their order, source attribution | Type-specialized opcodes, register assignment, explicit duplicates | A structured preparation error | G-023: the Core and scalar models (the Core model also admits bounded `for` and `while` loops and direct calls with `inout` writeback between generated functions: 96 programs match it on the tree walker and the VM, and it rejects both backends when a range's lowering is made wrong in an isolated copy, `tested`), the bytecode validator, and the metamorphic relations: renaming a binding, trading independent statements or functions, inlining a pure `let` read once, extracting statements into a function with `inout` writebacks and adding a dead branch leave the VM's output, panic message and exit unchanged on 720 generated programs per rewrite (`tested`), and each relation catches a deliberately wrong rewrite of its class applied in an isolated copy (`tested`) |
| Ownership optimization (WIR-M) | Structurally valid bytecode with explicit duplicates and unwind metadata | Observable values; every cleanup obligation and its order; for a linear resource, exactly one owner and exactly one close; for an ordinary value, which any number of counted references may share, every retain matched by one release and no read of a released reference; aligned metadata | Last-use transfers, projection borrows of stable bases, release placement on CFG edges | None needed: a shape the pass cannot prove keeps its explicit duplicate | G-023: the relational ownership model on both sides of the pass, validation before and after. The validator's place-hole and capture-window checks are `implemented`: no read, projection or transfer reaches a hole a `Move` operand, `TupleWrite` or consuming iteration left unfilled, and every closure capture window covers the captures its body uses. Declared capture arity and storage, parameter modes, exact direct-call writebacks and inout initialization at return are also checked (ADR-0145 migration step 2, `implemented` and `tested`). Explicit operand modes supply transfer operations from which the independent ownership validator derives live-owner, moved-path, vacancy and resolved writeback-delivery state. Its analysis is `implemented` and its reviewed source controls are `tested`; corrected stage-5 corpus, codec, runtime-counter and compiler-cost evidence is `tested` in the [semantic-oracle record](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/semantic-oracles-2026-09-05.md#2026-10-09-corrected-stage-5-corpus-and-measured-costs). Pointwise classes remain trusted typed facts, and cleanup order is tested separately by ordered traces. The metamorphic relations move last uses, call boundaries and writebacks around the pass, and the VM's observations do not change (`tested`, 720 generated programs per rewrite) |
| WIR-M to native (Cranelift) | Pointwise representation facts and hot-path eligibility ([ADR-0107](../decisions/0107-native-optimization-follows-pointwise-proofs-and-ownership.md)) | Results, traps and defined signals; the order of guest-visible effects; cleanup obligations and their specified order; logical call admission under the declared profile ([ADR-0137](../decisions/0137-call-depth-is-a-declared-execution-budget.md)); the source attribution the language promises; the live state a tier exit transports; and, as [ADR-0086](../decisions/0086-native-execution-holds-the-performance-gate.md)'s differential obligation on the tier rather than a guest-observable fact, agreement with the VM on driver observations and memory counters for every operation the lowering implements, with scheduler turns kept at the fuel checkpoints where cancellation is delivered | Representation specialization, register allocation, local optimization | An eligibility refusal, or a fallback to the VM that transfers live values, cleanup and permits without replay or recharge | G-023 and G-027: scalar vectors, the differential gate, the transition reference, the Core reference's 96 loop-and-call programs on the VM with native regions, where runs start a native region 67 times, in 32 of the programs (in the other 64 no native code runs), and native code compiles none of their generated functions whole (`tested`), and all five metamorphic relations on the VM with native code over the same 720 generated programs per rewrite as on the tree walker and the VM (`tested`), extraction since the repair of the native miscompilation of a `match` passed as a call argument that it exposed ([native correctness record](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/native-correctness-2026-09-26.md#a-match-passed-as-a-call-argument-2026-10-03); [oracle record](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/semantic-oracles-2026-09-05.md#metamorphic-relations-2026-10-02)). Of each relation's 1,440 native-enabled runs, the programs and their rewrites, 91 to 102 run wholly as compiled code, entering `main` at its first instruction with no fallback to the VM, and the rest run native regions with the VM running the rest; each test reports its counts and fails below half of them (`tested`), so these relations are complete-native evidence only for those runs. The pass's invariant check on emitted code is Cranelift's IR verifier, set on explicitly in debug and release builds: it checks each function native lowering emits before Cranelift optimizes it, after each of Cranelift's IR passes and before machine code is emitted (`implemented`), and a malformed function is refused with a verifier error (`tested`). It establishes well-formed Cranelift IR, its types, dominance and signatures, not that the IR computes what the WIR-M body does. In release builds it costs about a tenth of native compile time (measured on 120 generated programs) |
| WIR-M to the portable image (WIR-L) | The admitted scalar contract | The contract and its budgets ([ADR-0114](../decisions/0114-portable-bytecode-is-a-closed-runtime-contract.md), [ADR-0115](../decisions/0115-portable-images-are-verified-and-budgeted.md)) | Canonical encoding | Validation failure before any effect | The artifact, runtime and runner gates |

The observations every runtime transformation must preserve, whether it is one of the
passes above or an optimizer experiment that would join them, each with the contract
that makes it observable: the result or the defined failure ([spec/07](../spec/07-errors.md),
T1); the order of guest-visible effects, which is the driver trace of
[ADR-0083](../decisions/0083-one-runtime-driver.md); every cleanup obligation and its
specified order ([ADR-0082](../decisions/0082-linearity-is-structural.md),
[spec/12](../spec/12-resources.md)); logical call admission under the chosen execution
profile ([ADR-0137](../decisions/0137-call-depth-is-a-declared-execution-budget.md)),
whose typed resource-limit outcomes are contractual and are never weakened by an
optimization; the source attribution the language promises, panic text and frames
included; and the correct transfer of live state on a tier change
([ADR-0107](../decisions/0107-native-optimization-follows-pointwise-proofs-and-ownership.md)).
Three further obligations are qualified by their own contracts rather than assumed.
Scheduler turns are preserved at the fuel checkpoints of [spec/11](../spec/11-concurrency.md),
because cancellation is delivered there and T6's preemption bound is stated there; an
exact interleaving is promised nowhere.
Under replay ([ADR-0030](../decisions/0030-deterministic-simulation.md),
[ADR-0083](../decisions/0083-one-runtime-driver.md)) the recorded driver trace must match
and the first byte-visible divergence is rejected, which says nothing about internal
implementation steps. Memory counters must agree between native and VM execution for
every operation a native lowering implements
([ADR-0086](../decisions/0086-native-execution-holds-the-performance-gate.md)), a
differential check of the same reference-counting decisions on both backends and not a
guest-observable quantity. Everything else, allocation counts and scheduler traces beyond those
contracts, belongs to separate cost and replay measurements, never to the equivalence
claim. Negative controls are part of the
contract: a deliberately wrong transformation, applied in an isolated checkout as the
retained sensitivity experiments were, must be caught by the independent expectations,
and no production pass is weakened to show it. Alive2 and VeriISLE are precedents for the
bounded native check, not validators for WIR or for this frontend.

### Bounded semantic references

The [2026-10-09 reference extension](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/semantic-oracles-2026-09-05.md#2026-10-09-wider-core-references-and-complete-native-domain)
adds independent observations beside the pass-contract table. Standard-library-only
models admit 57 capture cases and 14 owner-delivery cases, including ordered
cleanup on ordinary and abnormal exits. Typed primary and suppressed failures and output
are compared with the tree walker, VM and native-enabled VM, `tested`. The latter may
fall back to VM execution and supplies no complete-native claim for those cases.

A finite scheduler model enumerates legal blocking, wakeup, shielded cleanup and nested
join transitions. Declared-depth and cleanup profiles run under FIFO and four seeds on
both VM paths. The suspension adapter also records actual runnable queues and the selected
task while cleanup parks at receive and join, and requires helper completion before close
returns, `tested`. This certifies the named protocols through observable projections;
it does not inspect every private task slot or prove general scheduler quiescence.

The separate translation domain requires complete native admission for 2,521 finite
arithmetic and control cases, plus three declared-depth profiles. Int answers use wider
integer arithmetic; Float answers reject non-finite results and compare result bits.
Incomplete native exits fail the comparison, and floating remainder is explicitly outside
the lowering domain. These checks are `tested` validation of that named domain, not a
proof for arbitrary native code. Isolated wrong source, WIR, ownership, native-transfer,
Core, depth and arithmetic transformations are detected by unchanged expectations;
the corrected suspension observation separately detects a deliberately omitted join.

### Failure declarations

Source compilation gives each bytecode body a catalogue of semantic failure sites:
`try` propagation, panic, assertion, host error, cleanup, cancellation, resource
limit and child-task failure. A site has a body-local identity and a source origin,
or an explicit host-entry origin. Entry and instruction probes reference those
identities and distinguish outcome branches, signals and boundary consultations.
The catalogue declares possible failures; counting an instruction does not establish
that its failure occurred.

Try and assertion outcome probes share an identity with their completed signals.
Ownership insertion preserves identities and carries applicable cancellation,
child-task and cleanup boundary probes onto continuation instructions. It does not
copy outcome or signal probes onto those instructions. The validator checks
alignment, origins, probe compatibility and required declarations after the existing
structural, initialization, ownership and borrow checks. This producer contract is
`implemented`, with bounded controls `tested` in the
[failure-origin record](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/semantic-oracles-2026-09-05.md#2026-10-09-compiler-failure-origins).
Constructed and portable programs may execute without a source catalogue. Runtime
observations and CLI failure-path reporting are `tested` through the
[test coverage and fault matrix](tooling.md#test-coverage-and-fault-matrix); G-058 is held at `80cf76c` ([declaration](../declarations/m1.md)).

## Diagnostics are data

Every diagnostic is a structured object rendered secondarily as friendly text:

```text
Diagnostic { code, severity, span, labels, message,
             fixits: [{ message, edits, applicability: MachineApplicable | MaybeIncorrect }] }
```

The **applicability** field decides what `wzi fix` may do, as in Rust: only
`MachineApplicable` suggestions are auto-applied, and everything else stays a suggestion.
One diagnostic serves the terminal, an editor, CI and coding tools, including the effect
fix-its (`write uses io`). `wzi capabilities` marks a `proc` requirement "full-authority
equivalent"; a review summary of what a change adds is designed with package diffs
([authority.md](authority.md#layer-4-manifests-computed-never-promised)). Message style:
state the fact, show the code, list concrete fixes; never bare codes. `--format sarif` is
emitted for GitHub code scanning and CI interop (SARIF is an interchange format, never the
internal model).

## Stage 0 and self-hosting

Stage 0 is **Rust** (implementation tool, not conceptual foundation), optimized for
correctness, simplicity, debuggability, and speed of semantic experimentation, in that
order. Self-hosting closes the compiler and the first-party tools at a reproducible fixed
point: stage 0 builds A, A builds B, B builds C, and B and C are byte-identical after a
written normalization list
([ADR-0127](../decisions/0127-self-hosting-closes-the-compiler-not-the-runtime.md)). It is
**gated on the declared Foundation Baseline** of
[ADR-0126](../decisions/0126-stability-is-earned-in-stages.md), not on a date and not on a
version survived, and it lands at M4 in the [program map](../../ROADMAP.md#program-map).
The runtime substrate (the scheduler, reference-counting primitives, the allocator, and
code generation) may stay Rust until replacing a component creates concrete value:
self-hosting means the compiler, not zero Rust.
