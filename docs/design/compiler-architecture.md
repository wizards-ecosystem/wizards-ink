# Design: Compiler Architecture, IRs, Backends, and the Queryable Compiler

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
   ↓ lowering: monomorphization, match compilation, RC insertion + elision + reuse,
     explicit suspension points
WIR-M   mid-level: explicit control flow, resolved memory decisions
   ↓
WIR-L   low-level: bytecode / Wasm / Cranelift input
```

MLIR's lesson, applied: **don't erase semantic information prematurely**: diagnostics,
security audits (`wzi effects`, `wzi capabilities`), `wzi explain-memory`, and AI tooling
all read WIR-H. Backend order: tree-walking interpreter over typed AST (v0.1) → bytecode
VM (v0.2, **shipped**) → Cranelift native (pre-package gate, **shipped**) → WebAssembly
(v0.3; LLVM not planned). **A supported semantic surface never depends on the backend**,
the spec plus decided designs define one meaning, and each backend must implement it or
refuse the unsupported program explicitly. The shared non-concurrent corpus and semantics
probes run on both live backends and require byte-identical output, panic text and stack
trace included. VM-only concurrency cases instead require the tree-walker's named refusal
and successful VM execution.
The tree-walker is **frozen at the v0.1 language** and serves as a reference backend: green
threads need frames that are data, which is the VM's design and not the walker's, so a
program using `spawn`/`scope`/`Channel` is refused there in as many words. The gate reads
that refusal and checks the VM ran the program, so the two backends are held identical over
everything both implement, and nothing is quietly skipped.
Both backends keep guest call frames as data. The tree-walker drives the typed AST with
its own explicit continuation machine; it does not borrow the VM's bytecode or native
stack. The [G-027 implementation](../research/guest-depth-runtime-2026-09-05.md)
replaces the fixed call-depth panic policy with the declared per-task budget and typed
FD-08 outcome of [ADR-0137](../decisions/0137-call-depth-is-a-declared-execution-budget.md);
[STATUS.md](../../STATUS.md) states what holds today.
Its execution machinery is independent, but it shares parsing, lowering,
checking and primitive implementations with the VM. Backend agreement alone therefore
does not establish a semantic law; G-023 requires expectations derived independently
from the Core rules and spec beside that comparison.
Two guarantees that make that pledge real (from the research
pass): Map iteration is insertion-ordered, and every backend traps before Float arithmetic
can produce a non-finite value ([spec/03](../spec/03-types.md)).

G-027's shared admission owner tracks semantic call permits independently of diagnostic
traces and register frames. The implemented native lowering returns guest-call requests to
one heap-continuation driver for both VM-hosted and standalone native execution. A semantic
call requests a target, argument owner, source site and caller
continuation; admission precedes body execution and return resumes that continuation.
Ordinary arithmetic/loops remain native. Inline and guarded-return summaries preserve each
logical admission; VM fallback transfers live values, cleanup and permits without replay
or recharge. Unsupported semantic operations remain explicit eligibility refusals.
The implemented producer no longer recurses through machine guest calls or relies on the
old native machine-depth guard. Its continuation controls, independent transition reference and
portable countdown retain separate evidence scopes in the runtime record.
Larger host stacks or silently routing every call through VM do not implement this contract.

Backend specifics decided by the research pass ([research/runtime.md](../research/runtime.md)):

- **The VM is register-based** (wasmi/Lua-5 lineage; ~46% fewer executed instructions
  than stack designs), with function-local register frames on a contiguous per-task
  value stack. Opcodes are **specialized by static type at compile time** (`add.i64`),
  no inline caches, no NaN-boxing (both solve dynamic-language problems Wizzy doesn't
  have). Dispatch: structured `loop+match` first, tail-call dispatch behind the same
  handler interface when Rust's `become` stabilizes. VM generics execute **type-erased**
  (dictionary passing once trait bounds exist); monomorphization is an AOT-backend
  concern.
- **Green threads are plain data** (shipped in v0.2): guest frames live on heap-allocated
  VM stacks, and a context switch is three vector swaps back into the scheduler loop, with no
  assembly, portable everywhere including Wasm. Every blocking instruction is written to
  be **restartable**: parking rewinds the program counter by one, so a wake-up needs no
  resume point and a spurious one costs nothing. There is no host-stack edge left: the
  higher-order library functions are Wizzy source in the prelude, so nothing calls back
  from Rust into a guest body. Native stackful coroutines appear only at host-reentrancy edges. Scheduler
  slots are **recycled**: a `Task<T>` handle owns the answer, so the moment a thread
  retires its slot goes back on a free list, and a program that spawns forever does not
  grow forever. Channels are reference-counted like any other value.
- **Cranelift's division of labor**: it contributes register allocation and local
  optimization only; every ownership-aware transform, meaning RC insertion and elision, borrow
  inference, drop specialization, and drop-guided reuse, happens in **WIR-M before
  lowering** (as Perceus does in Koka). This is also what keeps RC behavior identical
  across backends.
- **Native facts are pointwise.** WIR-M carries an optional scalar representation for
  each instruction result, kept aligned through memory rewrites; a reused register's
  later type never proves an earlier producer. Direct tree-field caching requires a
  transitive read-only proof. Tree aggregates use state-local append-only arenas, while a
  compiled program may retain one cleared high-water buffer only after the last handle to
  its former storage dies. Native return exports parameter state before `inout` delivery,
  and a taken place keeps its `Unit` writeback hole across tier exits. Specialized direct
  frames never address root-register helpers: an unproved representation falls back before
  mutation, explicit-window helpers validate the whole window, and the caller accepts only
  a result tag consistent with the checked signature. Native borrows retain their exact
  representation family. Yielded direct frames preserve and later consume the exact call
  argument window, reuse bounded snapshot storage, and abandon partial suspension
  transactionally. Compact task slots retire at the final native handle, successful joins
  consume that handle, and map capacity proofs remain geometrically bounded allocation
  hints. These proof and ownership boundaries are executable invariants, not profile
  assumptions
  ([ADR-0107](../decisions/0107-native-optimization-follows-pointwise-proofs-and-ownership.md)).
- **Wasm**: the VM-compiled-to-Wasm backend runs green threads with no Wasm support at
  all; the direct-AOT backend gates on the stack-switching proposal (Asyncify as
  fallback); linear-memory RC always, never WasmGC; emitted WASI components carry WIT
  worlds mirroring the capability manifest.

## The compiler is a queryable service, built that way from day one

Traditional compilers serve one client (a human running a batch build). Wizzy's compiler
assumes five: human, IDE, CI, static analyzers, and AI agents. To avoid the rewrite
every batch compiler eventually faces, **stage 0 is built on a Salsa query spine from
its first commit** ([research/syntax-tooling.md](../research/syntax-tooling.md)):

- Crates: `salsa` (incremental memoized queries, the extraction of rustc's query
  system), `rowan` (lossless error-tolerant CST), `la-arena`, `line-index`.
- Parser: hand-written resilient recursive descent + Pratt (matklad's rust-analyzer
  recipe), never panics, always yields a full tree with error nodes.
- Query graph: `parse(file)` → `item_tree(file)` (**outline-first**: signatures without
  bodies, the Kentucky Mule result that makes body-checking embarrassingly parallel and
  incremental) → `type_of(def)` → `check_body(def) -> Vec<Diagnostic>` → `eval(def)`.
  **The v0.1 tree-walker is just another query** over the same database.
- The typed AST is a **flattened arena** (u32 indices, types in side tables: the
  design literature reports large interpreter speedups from that locality, and a
  postorder flattened AST is already half a bytecode; this repository retains no
  measurement of its own for that choice); environments are per-frame slot vectors
  resolved at check time (which *is* the VM's register model). v0.1 carries into v0.2
  instead of being thrown away.
- One library crate; the `wzi` CLI, the persistent JSON-RPC service, the LSP server, and
  an **MCP server** are thin frontends over one compiler query engine. Each protocol maps
  the operations it supports; their wire-level catalogues are not identical.

Execution is a fallible transition, not a convention between those queries and a backend.
Only a diagnostic-free check bound to the exact analyzed module order can compile or run;
the bound AST is available to clients only by immutable reference,
bytecode is privately tied to that check, and native code to that bytecode. Invalid entry
indices, stale units, and cross-program backend objects are structured preparation errors
([ADR-0100](../decisions/0100-only-bound-clean-programs-execute.md)).

The catalogue API (same engine the CLI uses), **shipped in v0.2** through `wzi serve`
and `wzi mcp` over one dispatch table; `wzi lsp` maps its supported editor operations
into the same engine:

```text
open(file|root)                  edit(file, source)
diagnostics()                    sarif()
typeAt(position)                 expectedType(position)
allowedEffects(position)         symbols(position)
members(position)                hover(position)
definition(position)             effects()
holes()                          fits(position)
format(file)                     explain(code) / explained()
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

`possible_tokens(position)` is still last, for the reason below. `expectedType` answers
from the checker's own result today; the version that answers *between* tokens arrives
with typed holes.

An agent asks *"what can legally appear here?"* instead of guessing:

```json
{
  "expected_type": "Result<User, net.Error>",
  "allowed_effects": ["net"],
  "visible_symbols": ["user_id", "client", "retry_count"]
}
```

Priority order, set by evidence about what agents actually use (the
generate → compile → read structured diagnostics → fix loop dominates):
(1) `diagnostics(partial_program)` with fix-its, (2) `expected_type` + ranked hole fits,
(3) the MCP server exposing both, (4) `allowed_effects`, (5) `possible_tokens` **last**.
Logit masking only pays inside an inference server, so it waits for a completion/FIM
integration; until then the grammar is published machine-readably to keep that door
open.

**Generation-time queries (committed in ADR-0023 decision 5, from the 2026 alignment
audit [research/alignment.md](../research/archive/alignment.md)):** the 2025 research wave
(type-constrained decoding at PLDI 2025, Hazel's typed holes for language models at
OOPSLA 2024 and its incremental typing at OOPSLA 2025) says AI-era compilers are judged on
*generation-time* questions as well as after-the-fact diagnostics. What ships today is the
inhabitation half: `expectedType` answers between tokens on recovered paths, `holes` and
`fits` rank candidates by type and by the enclosing authority budget, and
`contextFor(hole)` assembles the expected type, the scope, and the related definitions
([ADR-0029](../decisions/0029-marked-core.md)). A general **prefix-typability** query,
whether a token sequence can still extend to a well-typed program, is not built and has no
roadmap row; the decoding-side queries that would consume it were decided against under
ADR-0029 until Wizzy owns an inference loop, and whether the prefix query itself stays
committed, is deferred, or is refused is an owner decision recorded in the
[documentation reset](../research/documentation-reset-2026-09-06.md#owner-decisions-required).
The shipped queries are incremental on the Salsa spine and serve structure editors and
refactoring tools as well as agents: one API, two audiences.

## Partial programs and typed holes

Editors and agents live in broken intermediate states, so the frontend degrades

gracefully, with Hazel's marked-calculus principle adopted from day one: **the checker
produces a typed result for every parseable program** (error nodes get an error type
that unifies with everything, so one mistake never cascades into fifty). `???` is a
first-class **typed hole**, **shipped early**: it arrived with the query API rather
than waiting for v0.3, because the queries are what make it worth having:

```wzi
fn get_user(id: Int) -> User {
    ???
}
```

```text
hole: expected User
allowed effects here: net
in scope: id: Int, client: HttpClient
fits (ranked): client.fetch_user(id) · refine: client.get(_) 
```

Hole fits follow GHC's proven design: expected type from bidirectional checking, ranked
candidates (exact match first, then refinement fits needing ≤2 arguments, capped), served
as JSON by the `holes` and `fits` queries. Wizzy adds one question GHC cannot ask: a
candidate whose effects the enclosing `uses` clause does not allow **is not a fit**,
however well it types, so the ranking knows the difference between code that would
compile and code that would compile *here*. A function that still has a hole is exempt
from clause checking in both directions, because a clause is a proof about a body and
this body is not written yet. *Executing* a hole traps with the type that belonged there,
identically on both backends; Hazel-style evaluation *around* holes is a research option
for later.

## Diagnostics are data

Every diagnostic is a structured object rendered secondarily as friendly text:

```text
Diagnostic { code, severity, spans+labels, message,
             fixits: [{ edit, applicability: MachineApplicable | MaybeIncorrect }] }
```

The **applicability** field (Rust's lesson) is what makes `wzi fix` trustworthy: only
`MachineApplicable` suggestions are auto-applied; everything else asks. One diagnostic
serves terminal, IDE, CI, and agents, including Dial-3 effect fix-its (`add uses net`)
and review-facing capability summaries ("this change adds `proc.spawn`, full-authority
equivalent"). Message style: state the fact, show the code, list concrete fixes; never
bare codes. `--format=sarif` is emitted for GitHub code scanning and CI interop (SARIF
is an interchange format, never the internal model).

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
