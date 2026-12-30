# Wizzy Core

Wizzy Core is the executable mathematical relation for the language specified here. Given a
checked surface program and a machine configuration, the rules below determine the next
configuration or name the exact choices a runtime driver may make. No Rust behavior is
part of the definition.

Decision: [ADR-0023](../decisions/0023-theory-first.md), sequenced by
[ADR-0042](../decisions/0042-theory-sequencing.md), with the completeness gate defined by
[ADR-0085](../decisions/0085-the-core-gate-is-an-executable-relation.md). The surface
chapters remain normative for syntax and primitive data operations. The generated
[prelude inventory](../spec/prelude-inventory.md) is the closed primitive signature and
behavior table used here.

**Evidence status.** The relation and propositions T1-T14 are `specified`: every domain,
judgment, transition, and elaboration they quantify over is defined below. T1, T2, T3, T4, T7
and T8 to T13 are `argued` for the actor-free fragment in
[arguments.md](arguments.md) under the premises stated there. Their actor clauses and T14
are only `specified`; none is `mechanized`. This document states propositions and does not
hold their proofs.

[ADR-0137](../decisions/0137-call-depth-is-a-declared-execution-budget.md) extends this
relation with declared guest-call depth and resource-limit propagation. That extension is
accepted, specified, and implemented: the
[runtime record](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/guest-depth-runtime-2026-09-05.md) is its implementation
evidence, and [STATUS.md](../../STATUS.md) states what holds today.

The relation covers the shipped compiler:
modules, nominal data, generics and derived traits, fixed-width integers and raw floats,
values and mutation, functions with by-value, `read` and two-phase `inout` parameters,
function types with effect rows,
constants, effects and marks, interfaces and `try` conversion, resources, scopes, tasks,
channels and moves between them, supervision, capability values and their crossing into
tasks, the network, child processes and secrets, native bindings and components,
cancellation, panic, resource-limit outcomes, driver effects, and process termination.
`Shared`, information-flow labels, refinements, tagged strings and user trait
implementations are outside this version, and so are package resolution and
the install diff, which [§9](#9-deliberate-boundary) bounds. Actors
([ADR-0232](../decisions/0232-an-actor-serves-one-call-at-a-time-and-every-call-waits-for-its-reply.md):
`[S-ACTOR]`, [§6.5](#65-actors), T14) are specified and not implemented: no engine or oracle runs
them and no program claims their rules.

**Fixtures.** The corpus programs that exercise a rule claim it in a `// rules:` header, and
`crates/wizc/tests/corpus.rs` fails while any rule is claimed by no passing program, a rule
other than an `S-` rule only by a `run` program. The [locked component
comparison](../../crates/wizc/tests/corpus/oracle.rs) exercises `P-COMPONENT`
and `R-DIRTY` with guest resources and a Wizzy callable that returns or
raises a panic. On x86-64 and AArch64 Linux,
[`native_core_coverage`](../../crates/wizc/tests/corpus/bootstrap.rs) supplies
`G-EVIDENCE` and `R-DIRTY` through a locked native binding and callbacks that
return normally and raise a panic. Other targets exempt only `G-EVIDENCE`
([ADR-0204](../decisions/0204-the-core-gate-is-an-exhaustive-match-and-corpus-coverage.md)).

---

## 1. Closed domains

All identifiers below are nominal natural numbers allocated during elaboration. Equal
printed names do not imply equal identifiers.

### 1.1 Program and types

`[G-PROGRAM]` A Core program is:

```text
P = (Delta, F, K, B, Close, I, C, entry)

Delta : nominal datatype id -> declaration
F     : function id -> function body
K     : constant id -> (initializer, dependency list)
B     : primitive id -> primitive descriptor
Close : resource datatype id -> function id | primitive id
I     : interface id -> (type parameters, requirements)
Act   : actor id -> (state datatype s(a), field mutabilities, init(a), fns(a))
C     : conformance id -> (type parameters and bounds, head, interface id,
                           interface arguments, requirement -> function id)
entry : function id
```

A requirement has a name, parameter types with their by-value, `read` or `inout` modes, a result type and an
authority ceiling, written over the interface's parameters and `Self`. A conformance's
head is a nominal datatype id or an intrinsic type constructor, applied to the
conformance's own parameters in order. A type parameter carries structural bounds and
interface bounds `alpha : i<sigma*>`. A function's or a conformance's parameter carries
`Copy` unless it is declared `resource`; a datatype's or an interface's parameter carries
only the bounds it writes.

A datatype declaration fixes its type parameters, structural bounds, opacity bit,
resource bit, and ordered constructors. A one-constructor declaration is a struct. The
primitive descriptors are exactly the rows marked `primitive` in the generated inventory;
each carries its signature, nominal authority set, behavior facets, possible and
ordinary-path cleanup type-parameter positions.

An actor declaration `a` fixes `s(a)`, a one-constructor non-resource datatype of `Delta`
whose fields are the actor's fields in declaration order, each `var` or `let`; `init(a)`, a
function of `F` that builds the state (`[S-ACTOR]`); and `fns(a)`, the functions of `F` declared
in its body, whose leading parameters are its fields, all `inout`, in declaration order.

`Close[d]` is the program's `close(r: d)` for a resource the program declares, and for a
compiler-owned resource it is the primitive `close` whose one parameter is `d`: `fs.File`,
`Revoker`, `process.Child`, `process.Pipe`, `net.Listener` and `net.Socket`. A plan entry
`Close[d](v)` that names a primitive is a `[P-CAP]`, `[P-PROCESS]` or `[P-NET]` step, and
holds no guest-call permit.

`[G-TYPE]` Closed Core types are:

```text
tau ::= Int | Fixed(k) | Float | Raw(w) | Bool | String | Bytes | Unit | Never | Error
      | Tuple(tau*)
      | DataType(d, tau*)
      | List(tau) | Map(tau, tau) | Set(tau) | Deque(tau) | Heap(tau)
      | Fn(tau* -> tau ! phi)
      | Task(tau) | Channel(tau) | Actor(a)

k   ::= i8 | i16 | i32 | i128 | u8 | u16 | u32 | u64 | u128
w   ::= binary32 | binary64
phi ::= forwarded | row(A)
```

`Error` is recovery-only. No successfully checked program contains it. `Int` is the
signed 64-bit domain, also spelled `Int64`; `Fixed(k)` is the integer domain of `k`, and
`Byte` spells `Fixed(u8)`. `Float` is finite binary64; `Raw(w)` is an IEEE 754 value of
width `w` including infinities, signed zeros and NaN payloads. `Bytes` is the domain of
finite octet sequences; it is not `List(Fixed(u8))` and carries no text encoding.

A function type is structural except for its row `phi`, the authority a call through a
value of that type may exercise. `forwarded` occurs only at the top of a declared
function's or requirement's by-value or `read` parameter type and makes that parameter a
forwarded position of `[G-SUMMARY]`. Every other function type has `row(A)` for a finite
set `A` of nominal authority ids: a bare type in a field, payload, result, type argument,
`inout` parameter or constant annotation has `row({})`, and a row the checker infers for
a body annotation or an unannotated constant is settled to the join of the authority of
every function value that reaches it before Core; a constant's is settled before any
body reads its type. Exact capture summaries
remain attached to concrete function values and resolved call targets; a stored `Fn`
type carries only its row.

A declared function or requirement additionally records each parameter's mode, which is
by-value, `read`, or `inout`. A direct call may resolve to any of these declarations.
A declaration with a `read` parameter is not a function value (`read-fn-value`), and neither
is one with an `inout` parameter (`inout-fn-value`): `Fn` has only by-value parameters, so
every call that lends or passes a place resolves to a declaration or a primitive. A closure may call such a
declaration directly, but the closure's own parameters remain by-value. The `read` half of
this distinction is [ADR-0164](../decisions/0164-a-query-reads-its-receiver.md), and the
`inout` half is [spec/05](../spec/05-functions.md). A declared by-value parameter can also
carry the `transfer fn` contract checked at `[S-CALL]`. The contract belongs to the
declaration's parameter and leaves the function type's row unchanged.

### 1.2 Capture summaries

`[G-SUMMARY]` A summary is the ADR-0080 tuple:

```text
S = (A, O, P, Q, H, E, U)

A : finite set of nominal authority ids
O : finite set of (authority id, ambient | captured | supplied | retained)
P : finite set of forwarded callable/capability parameter positions
Q : finite set of type-parameter positions whose cleanup may run
H : subset of {state, suspend, nondeterministic, terminate, nonportable}
E : finite set of (component-enforced | trusted-native | opaque-native, foreign id)
U : Boolean unknown/top bit
```

Join is componentwise union and Boolean disjunction. `top(S)` holds exactly when `U` is
true. Calling a known function substitutes actual summaries for positions in `P`, adds
cleanup summaries selected by `Q`, and joins the result. Crossing a closure boundary
changes a reachable origin's provenance to `captured`; a capability argument changes it
to `supplied`. A `retained` origin records authority held by a function value the body
stores, returns or passes into a position whose row admits it; it is not in `A`, and
calling the function does not exercise it. The source `uses` projection is canonical
`(A, P, Q)` authority only. Behavior facets and `U` never disappear under projection.

Beside `O`, a summary carries `amb(S)`, the authority ids an ambient primitive contributes,
whatever provenance their origin in `O` later takes: the ambient primitives of the body add
theirs, an interface-bound call adds every id of the requirement's ceiling, because the
implementation it reaches may use one, and a call of a known function, a cleanup the term may
run and every function value the body names, in whatever position it flows to, join theirs. Naming a
constant, and calling a function with an argument left to its default, join the `amb` of every
function the constant's initializer or the default's expression names, through each constant it
names in turn; that adds nothing to `A`, and a call through the value contributes its row as
`[S-CLOSURE]` states. `amb` grants nothing; `[S-AMBIENT]` and `[E-ROOT]` read it.

`[G-EVIDENCE]` `E` is the evidence set of ADR-0197. A foreign function or component export
contributes one entry naming its class and itself; a call, an interface-bound call, a stored
callable and a generic instantiation join the callee's `E` into the caller's by union, so no
operation removes an entry. A function that creates a function value, and places it in a field,
a result or an argument, holds the value's `E`; a call that meets a bound with a conformance joins the `E` of that
conformance's implementations. Naming a constant, and calling a function with an argument left
to its default, join the `E` of every function the constant's initializer or the default's
expression names, through each constant it names in turn. `checked` is `E = {}`, the headline class of a summary is the
greatest class in `E` under `checked < component-enforced < trusted-native < opaque-native`, and
`E` grants nothing: it is not in `A`, and `top(S)` ignores it.

### 1.3 Places, values, patterns, and terms

`[G-PLACE]` A place is second-class:

```text
p ::= local(x) | p.field(i) | p.index(v)
```

It denotes storage but is never a value, has no type constructor, and cannot be captured
as a place. Index expressions are evaluated before the place is formed.

`[G-VALUE]` Values are:

```text
v ::= integer | fixed(k, n) | finite-float | raw(w, bits) | Boolean | string | ()
    | bytes(o*)
    | tuple(v*) | ctor(d, c, v*)
    | list(v*) | map((v, v)*) | set(v*) | deque(v*) | heap(v*)
    | closure(f, env, S) | builtin(b) | stride(r)
    | task(i) | channel(i) | actor(i) | chain(r)
```

`chain(r)` is the retained failure a `Fault` carries (`[R-DOMAIN-FAIL]`); it is immutable and
moves between tasks like any value of `Fault`, and the builtin `propagate` is the only
operation that reads it.
`fixed(k, n)` holds an exact integer `n` inside the domain of `k`. `raw(w, bits)` holds the
bit pattern of a width-`w` IEEE value; transport preserves every bit, and only arithmetic
canonicalizes a NaN. `bytes(o*)` holds a finite sequence of octets `0 <= o <= 255`; it is a
whole value like a list, so a slice of it is another `bytes` value and no value is a view
of another (`[P-BYTES]`). `stride(r)` is the prelude's opaque `Stride`: it holds the one
`Range` value `r` and nothing else.

Map and set sequences are insertion order. Set membership and map lookup use structural
hash/equality, but iteration uses the stored sequence. A heap sequence is its canonical
nondecreasing pop order; it is a semantic value, not an exposed backing-array layout.
A closure's `env` captures values and internal cells; cells are machine locations and
cannot occur inside a guest value.

`[G-PATTERN]` Patterns are:

```text
q ::= _ | bind(x) | literal(v) | tuple(q*) | ctor(d, c, q*)
    | int-range(lo, hi, inclusive) | or(q+)
```

`match(q, v)` is a partial function returning bindings. It tries `or` alternatives
left-to-right, constructor and tuple fields left-to-right, and otherwise follows the
structural/literal relation. A wildcard succeeds with no bindings. An integer literal or
range is compared in the scrutinee's integer domain. Exhaustiveness is a static
requirement of `match`, so a checked match always selects an arm.

`[G-TERM]` Core terms are:

```text
e ::= v | read(p) | move(p) | mark(tau, e*)
    | tuple(e*) | ctor(d, c, e*) | list(e*) | map((e, e)*)
    | unary(op, e) | binary(op, e, e)
    | field(e, i) | index(e, e) | range(e, e, inclusive)
    | if(e, e, e) | match(e, (q, guard?, e)+)
    | block(stmt*, e) | closure(f, captures)
    | call(callee, value-args*; read-args*; place-args*)
    | primitive(b, value-args*; read-args*; place-args*)
    | return(e) | break | continue
    | loop(lk, e)
    | spawn(e) | scope(e) | supervise(e?, e)
    | actor-new(a, e*) | actor-call(e, f, e*)

stmt ::= bind(immutable | mutable, q, e)
       | assign(p, e) | evaluate(e) | assert(e, e?)

lk ::= iterate(q, e) | pretest(e) | infinite

callee   ::= f | e
read-arg ::= loan(p) | owned_read(e)
```

`f` in a callee is a directly resolved declaration, not a stored function value.
Arguments retain their written evaluation order and resolved parameter positions across
the three mode groups. `loan(p)` and `owned_read(e)` are second-class call arguments:
neither is a value or can escape its call. A loan reads caller-owned storage;
`owned_read(e)` gives the caller temporary ownership of the evaluated argument while the
callee reads it. Neither form is the Copy value read `read(p)`.

String interpolation, optional access, `try`, UFCS, labels/defaults, compound assignment,
ordering chains, `if let`/`while let`, struct updates, and collection constructor syntax
elaborate into this grammar in section 4.

### 1.4 Signals and machine configuration

`[G-SIGNAL]` Abrupt results are data:

```text
r ::= value(v) | return(v) | break | continue
    | panic(message, site, stack, suppressed*)
    | resource-limit(budget, limit, attempted, task, site, callee, stack, suppressed*)
    | cancel(site, suppressed*)
    | terminate(code, site, suppressed*)
    | component-trap(component, instance, code, message, site, stack, suppressed*)
```

`resource-limit`, `component-trap` and `terminate` are distinct from panic and cancellation. A suppressed
reason retains its own kind and site. The `guest-call-depth` budget counts calls,
`guest-memory` counts live guest bytes and `component-fuel` counts fuel. The carrier
represents `limit` and `attempted` as `u64`. The task and callee have logical
identities. The site names a source location or an explicitly unavailable host
entry. Stack and spawn provenance have no effect on depth.
[Spec/07](../spec/07-errors.md#execution-budget-failures) defines the host
discriminant and rendering.

`[G-MACHINE]` A machine configuration is:

```text
M = <P, L, memory, D, T, C, N, A, ready, current, event, primary, result>

L       immutable declared maximum guest calls per task
memory  (maximum guest bytes, live guest bytes) shared by every task
D       runtime-driver state
T       task id -> task state
C       channel id -> channel state
N       scope id -> scope state
A       actor id -> actor state
ready   ordered runnable task ids
current task id or none
event   scheduler decision number
primary absent or the first process-termination signal
result  absent or {code, stdout, stderr, trace, entry-error?, typed-failure?, failure?}
```

A task state is `<control, env, store, frames, calls, scopes, fuel, cancel-level,
cleanup-shield, spawn-site>`. Control is `eval(e)`, `deliver(r)`, `blocked(reason)`,
`unwind(r, plan)`, or `retired(r)`. A frame is one of the evaluation contexts in section 5. A scope
records its owner, children in spawn order, live count, first child failure, and whether
cancellation has begun. A channel is `<capacity, open, queue, send-waiters,
receive-waiters>`; waiter lists are FIFO. An actor is `<a, status, state, line>` ([§6.5](#65-actors)).

`L` defaults to 65,536. Every configuration from 0 through 65,536 must be supported;
larger `u32` values may be supported. Invalid or unsupported settings are refused before
creating an execution, without clamping. `calls` is the count of live admitted guest-call
permits in that task. Each successful semantic call owner holds one non-clonable permit,
separate from evaluation-context frames and diagnostic entries. Refused argument owners
and implicit cleanup calls hold no counted permit. `[R-CALL]` defines admission and
retirement. Suspension and backend transfer preserve those owners and counts.

For a fixed storage representation, `memory = (limit, live)` starts at
`(max_memory, 0)`. A reservation of `n` bytes succeeds when `n <= limit - live`
and increases `live` by `n`. Otherwise the reservation leaves `live` unchanged
and raises `resource-limit("guest-memory", limit, live + n, task, site, callee, stack, [])`.
The attempted total saturates at the maximum `u64`. Release subtracts the
original charge exactly once. Copying a reference or suspending the owning task
keeps the charge live. See [Spec/07](../spec/07-errors.md#guest-memory-budget)
for the charged storage and implicit cleanup exemption.

The representation fixes the sizes and lifetimes of allocations for this
relation. The executable Core interpreter checks values and control flow. It
does not model the byte layouts of the VM or native code.

Machine identifiers are chosen by the least unused natural number. This removes address
identity and makes allocation choices exact.

---

## 2. Static relation

### 2.1 Structural predicates

`[S-TRAITS]` `Show`, `Eq`, `Ord`, `Hash`, `Data`, `Transfer`, and `Copy` are greatest fixed
points over the following equations, so a type that refers to itself has a trait unless some
part of it refuses the trait:

- `Int`, every `Fixed(k)`, `Bool`, and `String` have all seven; `Float` has all but
  `Hash`; `Raw(w)` has only `Show`, `Data`, `Transfer`, and `Copy`;
- tuples and transparent datatypes have a trait exactly when every reachable field has
  it, except that a resource has only `Transfer`, exactly when every reachable field has
  `Transfer`;
- `List`, `Deque`, and `Option` follow their element; `Result` follows both parameters;
- `Map` follows key and value except it never has `Ord`; `Set` follows its element except
  it never has `Ord`; `Heap` follows its element except it never has `Ord` or `Hash`;
- `Fn`, `Channel` and `Actor` have only `Copy`; `Task(tau)` has none, whatever `tau` is, so a handle
  is moved and stays in the task that owns its scope ([ADR-0233](../decisions/0233-a-scopes-owner-cancels-a-task-through-its-handle.md));
- across its module boundary, an opaque non-resource has only `Copy`, exactly when every
  type argument has it; an opaque resource has none;
- the compiler's sealed nominals are the exceptions, and each has exactly the set listed:
  `Secret` has `Show`, `Transfer` and `Copy` and is not `Data` (ADR-0139), and a type holding
  one is not `Data` either; `Fault` has `Data`, `Transfer`
  and `Copy`; `Delegated<C>` has only `Transfer`, so it is moved, never copied; the
  resources `fs.File`, `process.Child`, `process.Pipe`, `net.Listener` and `net.Socket` have
  only `Transfer`; `Revoker` has none; and each delegable capability of `[P-CAP]` has only
  `Copy`, so it never satisfies `Transfer`;
- `Ord` implies `Eq`, `Hash` implies `Eq`, `Show`, `Eq`, `Ord` and `Hash` each imply `Copy`,
  and `Data` implies `Transfer` and `Copy`.

`Task(tau)` and `Channel(tau)` are well formed only when `Transfer(tau)`.

A public opaque non-resource is well formed only if its hidden representation satisfies
`Copy` for every substitution of `Copy` types for its parameters. Within the defining module,
and for a private opaque declaration everywhere it is accessible, structural modes follow
the hidden representation normally.

`Linear(tau)` holds for a resource datatype, for every `Task(tau')`, and
recursively for every tuple, datatype, list, deque, map value, option, or result that can
contain a linear value; it is the least fixed point, so a type that refers to itself is linear
only when some part of it reaches a linear one. A map key and a set element cannot be linear because both require
`Hash`, which implies `Copy`. Because `Task` and `Channel` payloads require `Transfer`, identity-owned
storage cannot contain functions, task/channel handles, or linear values that lack
`Transfer`; a `Copy` payload crosses by copy, a `Data` value or a `Secret` and whatever holds
one alike, and any other payload, a linear one with `Transfer` or a `Delegated<C>`, crosses by
move, with one owner at every instant.

### 2.2 Typing and ownership judgment

`[S-JUDGMENT]` The expression judgment is:

```text
Delta; Gamma; L; depth |- e : tau ; L' ! S
```

`Gamma` maps locals to `(tau, immutable | mutable | read | inout)`. `L` maps every structural
leaf place whose type is not `Copy`, each linear leaf and each `Delegated<C>` among them, to
`live`, `moved`, or `partially-moved(children)`. `depth` is the
lexically enclosing scope count in the current function/closure body. The judgment gives
the resulting ownership map and full summary.

The compositional rules below quantify over operands in written left-to-right order. Their
summaries join and each operand's output ownership state feeds the next operand.

`[S-VALUE]` A literal or constructed value has its structural type. Construction checks
arity and fields and joins operand summaries. Reading a place requires it live; it leaves
`L` unchanged when `Copy(tau)` and otherwise is a move. `move(p)` marks precisely the
selected structural leaves moved. Reconstructing a partially moved aggregate with all
missing leaves restores it to live.
A datatype declared opaque cannot be constructed, matched by a constructor pattern
or have a field read outside its defining module (`sealed-representation`); the capability,
handle, `Delegated`, `Revoker`, `Secret` and `Fault` nominals are opaque declarations of
compiler modules no program writes.
No move may select a linear leaf rooted in a `read` parameter. Copyable fields of that
parameter may be read normally; the entire parameter or a field path may be lent to
another `read` parameter. A read root is neither mutable nor an owner for cleanup.

`[S-BIND]` A binding checks its initializer, matches the irrefutable binding pattern, and
adds its structural leaves to `L`. Assignment requires a mutable/inout root, checks the
right side before writing, and marks the assigned aggregate live. A linear assignment
target must have every linear leaf of its current value moved: the exact moved place, or
an ancestor whose unmoved leaves are all non-linear, which the write discards
([ADR-0168](../decisions/0168-a-value-whose-linear-parts-moved-may-be-replaced.md)).
Leaves are enumerated through structs and tuples; any other linear component counts as
moved only when a move at it or above it is recorded. A target with a live linear leaf, a
borrowed target, or a read root is rejected rather than implicitly abandoned. Branches join only when their live/moved shapes agree; a diverging branch does
not constrain the continuing branch.

`[S-CLOSE]` In the body of `Close[d]`, the first parameter `x : d` is retiring, not an
ordinary owner ([ADR-0170](../decisions/0170-a-close-takes-its-argument-apart-and-never-closes-it-again.md)).
An own-constructor pattern is `ctor(d, c, q*)`, or `or(q+)` whose every alternative is
an own-constructor pattern. The only consuming uses of `x` are `match(move(x), arms)`
whose every arm pattern is an own-constructor pattern and `bind(m, q, move(x))` with `q`
an own-constructor pattern; a destructuring parameter pattern is such a binding. That use
marks `x` moved and adds the leaves `q*` binds to `L` like any destructure. Any other
move of `x`, including an arm or binding pattern `_` or `bind(y)` that takes the whole
argument, a wildcard first parameter, and a normal exit of the body with `x` live are
rejected (`resource-close-escape`), so every normal path of a checked close takes `x`
apart exactly once. No cleanup plan of the body
names `x` as an owner; while `x` is live, `[R-UNWIND]` cleans its fields instead.

`[S-CONTROL]` `if` requires `Bool`; `match` checks each reachable guard as `Bool` and each
body against one result type. `loop(iterate(q, xs), body)` requires `xs` to be `List`,
`Deque`, `Set`, `Map`, `Bytes`, `Range`, or `Stride`, whose element is the element type, the
`(key, value)` tuple for a `Map`, `Fixed(u8)` for `Bytes` and `Int` for a `Range` or `Stride`;
a `Heap` is not iterable; a linear iterable is consumed and each element is moved
to the binder. `loop(pretest(c), body)` requires `c : Bool`; `loop(infinite, body)` has no
entry condition. `break`, `continue`, and `return` have `Never`. `loop(infinite, body)` has
`Never` when `body` holds no `break` outside a `loop` nested in it, and every other loop
has `Unit`. A `block` whose `()` tail elaboration supplied for an absent one has `Never`
when one of its statements has `Never`. A loop back-edge requires
every place declared outside it to have its entry ownership state.

`[S-CLOSURE]` A closure captures `FV(body) - parameters`. A parameter of a declared function
is nonescaping when every occurrence of its name in the body is the callee of a direct call
outside any closure, spawn or `supervise` body written in that body, and the name is not
rebound; any other occurrence, including passing it as an argument, storing it or returning
it, makes it escaping. A closure is nonescaping exactly when it is written directly as the
argument for a nonescaping parameter of a directly resolved declaration; every other closure,
a spawn thunk and a `supervise` body included, is escaping. A nonescaping closure may retain
ordinary captured cells in the current task, so it may write a captured `var`. An escaping
closure requires every capture to satisfy `Copy`; capture copies the whole binding at creation, and
writing a captured `var` is rejected (`escaping-capture`). No closure other than a spawn
thunk or a `supervise` body captures a live value whose type is not `Copy`, a linear value or
a `Delegated<C>` (`resource-captured`); those two
capture by `[S-SPAWN]`. Concrete closures retain exact `S`. A function value flowing into a position
of type `Fn(...! row(A))` requires `U` false, no forwarded position in `P`, and the
authority projection of its summary contained in `A`; a public function's declared
ceiling, not its inferred authority, must be contained. Rows are ordered by inclusion,
covariantly in a function type's result and contravariantly in its parameters; every other
type constructor is invariant in its arguments. The enclosing function records the value's authority as `retained`. A
call through a value of that type has summary `A` as `supplied` origins with every behavior
facet, because the type does not say which function the value holds. A `forwarded`
parameter stays flow-sensitive while the callee only calls it.

A function value flowing into a position whose row is written empty (`[S-SPAWN]`) must also
hold no capability a crossing clause refuses
([ADR-0211](../decisions/0211-a-function-type-with-no-uses-holds-no-capability.md)). A closure
literal records the first of its own captures that meets a crossing clause of `[S-SPAWN]`,
judged as there, except that the capability clause exempts no `delegate` argument, since the
closure's body runs later in whichever task calls it, and the function clause applies wherever
the closure is written. The record flows with the value through bindings, branches and row
variables; a call joins none, and no enclosing function's summary holds one. A value carrying a
record is rejected at such a position (`capability-crossing`), after the containment check
above. Every function value at a position whose row is written empty therefore holds no
capability: a declared function has no environment, a closure's record follows it through every
binding, branch and row variable to the position, where it is judged, a forwarded parameter is
never stored, and a value read back from such a position was judged when it was placed there.

`[S-CALL]` A resolved call checks the callee and every argument, including read arguments
and inout-place index expressions, in written argument order, and only then begins
exclusive access to the inout places. Labels/defaults have already selected one parameter
order. Each read parameter has one plain-name binder. A linear argument that is a binding
or field path through a binding becomes `loan(p)` and must be live; the call keeps that
loan from argument evaluation until return or failure. A later argument may not move an
overlapping place. No inout argument may overlap a read loan of the same call, regardless
of written order. Other read arguments become `owned_read(e)`;
their temporary cleanup summary joins the call's summary, including when an omitted
argument evaluates a resource-bearing default. Read loans do not change `L`.

Inout places must have
mutable/inout roots and be pairwise nonoverlapping. A value argument may read a place the
call passes inout, because it is evaluated before access begins; a closure written in a
value argument may run while the call holds the places, so no place of its `Reads`
(`[S-READS]`) may overlap them (`exclusivity`). Each inout place must be live in the ownership
map produced by the last argument, so a place an argument moved is rejected as a use after
move. A place whose type is not `Copy` is taken for the call and a `Copy` one is copied
in (`[R-CALL]`); for ownership checking neither is moved, and the place is live after the call.
The result summary is the call-substitution operation from `[G-SUMMARY]`.

A resolved call to a declaration with a `transfer fn` parameter requires an explicit argument
with proof that it can be copied into a task
([ADR-0247](../decisions/0247-a-transferable-callback-keeps-its-effects.md)). The proof admits
a named function or builtin with no environment, an already proved callback parameter, or a
closure literal whose captures are copied values. Each capture must satisfy both `Copy`
and `Transfer` or be a callback with the same proof. The proof follows immutable aliases to
those values and rejects unknown provenance (`transfer-capture`). The by-value parameter
has no default (`transfer-default`), and a declaration with such a parameter cannot be used
as an ordinary first-class function value (`transfer-fn-value`). The declaration supplies
the proof to its body. Summary substitution forwards the argument's row as for any bare
by-value `fn` parameter.

`[S-PRIMITIVE]` A primitive call uses its inventory signature and bounds. Its summary is
the descriptor's authority origins and behavior facets. Collection mutations with an
inout first parameter obey `[S-CALL]`. `panic` has `Never` but no authority facet. `exit`
has `Never`, nominal `proc`, and `terminate`.

`[S-SPAWN]` `spawn(e)` requires `depth > 0`, checks `e` as if inside a fresh closure, and
requires its result type `tau` to satisfy `Transfer`. Each capture satisfies `Copy` and is
copied, or is linear, satisfies `Transfer`, and is moved: the parent's place becomes
`moved`. A linear capture without `Transfer` is rejected naming the part that cannot
cross. Authority crosses only inside `Delegated`
([ADR-0184](../decisions/0184-a-capability-is-a-value-its-minting-module-narrows.md),
[ADR-0211](../decisions/0211-a-function-type-with-no-uses-holds-no-capability.md)), so a
`Copy` capture `x` of `e` is further restricted by the parts its type holds, looking through
tuples, collections, `Option`, `Result` and the fields and payloads of datatypes, and, for the
function clause, through function parameter and result types, but never inside
`Delegated<_>`. An *occurrence* of `x` is a name in `e`, inside a closure written within `e`
or not, whose capture chain, followed outward through each closure between, reaches `x`; a
name bound within `e`, a local of a closure written within `e` included, is an occurrence of
no capture.

- (capability) when `x`'s type holds a delegable capability of `[P-CAP]` or `Revoker`, every
  occurrence of `x` must be the argument or receiver of a `delegate` call; any other
  occurrence is rejected (`capability-crossing`). `x` is copied into the child's environment
  like any `Copy` capture, but the only code that names it there is those calls, which the
  child evaluates, so the child uses the capability only through the `Delegated<C>` they
  build and the `receive` that unwraps it;
- (type parameter) when `x`'s type holds a type parameter of the enclosing declaration that
  has no `Transfer` bound, which a capability could instantiate, an occurrence is rejected:
  `missing-bound` when the type is that parameter, and `capability-crossing` when it holds
  one deeper;
- (function) when `x`'s type holds a function type whose row is not written empty, or one
  whose parameter or result types hold a capability or such a type parameter, `x` is admitted
  when it is a `transfer fn` parameter with proof from `[S-CALL]`. Otherwise it is admitted
  only when its type is that function type, it is a local of the body enclosing `e` bound
  once by `bind(immutable, ...)` to a closure literal none of whose own captures meets any of
  these three clauses, and no occurrence of `x` lies inside a closure written within `e`;
  otherwise it is rejected (`capability-crossing`), because a function value of other
  provenance may hold a capability.

A row is written empty when, settled, it is `uses` with no effect: a type written without
`uses` as a field, payload, result, type argument or nested parameter type has one, while the
row of a closure literal, of a local `let` whether annotated or not, of a forwarded parameter,
and any row the body leaves unsettled count as not empty. `[S-CLOSURE]` uses the same
predicate, so a function value whose type has a row written empty holds no capability, and
admitting it is the capability clause applied through it.

It has type `Task(tau)`. The spawned expression's summary joins the enclosing
function summary, and the enclosing function gains the `suspend` facet because its scope
waits for the task.

`[S-SCOPE]` `scope(e)` checks `e` at `depth + 1` and has its type and summary.
A value's region is the depth of the innermost scope whose tasks it may
hold a handle to: `spawn` has its scope's depth, a `let` binding its value's region, a
`var` its declaration depth, a closure parameter the closure's depth, a value of a `Data`
type zero, and any other value the largest region of its parts. A value whose region is
the scope's depth or deeper must not be the scope's value, be written to a place declared
outside the scope (assignment, `&` argument, mutating receiver), or leave the function by
`return` or `try` (`task-escapes-scope`). A handle passed to a function value is not
followed; `[R-JOIN]` defines a join that reaches it after the scope exits.

`[S-SUPERVISE]` `supervise(p?, e)` checks `e` as `[S-SPAWN]` checks a spawned expression,
judging occurrences as it does, except that no enclosing `scope` is needed (`depth` may be zero) and the function clause of
the crossing rule does not apply: the body runs inside its owner's extent, so a function value
of any provenance may cross, while the capability and type-parameter clauses do. It requires its result
type `tau` to satisfy `Transfer`. It has type `Result(tau, Fault)`, where `Fault` is the
compiler's own opaque `Data` type: it satisfies `Transfer` and `Copy`, and not `Show`, `Eq`,
`Ord` or `Hash`. `propagate` is a builtin of type `Fault -> Never`; no program writes `Never`.
`return` and `try` in `e` leave the body, as in any closure. A policy `p`, when written, has type `Restart`, and then
every capture satisfies `Copy`: a linear capture is rejected with
`restart-needs-copy-captures`, because a moved capture does not survive the first
incarnation. The summary of `e` joins the enclosing function's, and the enclosing
function gains the `suspend` facet because the domain waits for the body. `supervise` adds
no authority and no effect; a panic is no more tracked than elsewhere.

`[S-ACTOR]` For an actor declaration `a` with fields `x_1 .. x_n` of types `tau_1 .. tau_n`:

- each `tau_i` satisfies `Transfer` when every `Actor(_)` in it is taken to satisfy `Data`
  (`actor-field-type`), and a field writes its type, its initializer, or both;
- `init(a)` has one by-value parameter per field without an initializer, in declaration order;
  its body binds each `x_i` in declaration order, to that parameter or to the initializer checked
  with `x_1 .. x_(i-1)` bound immutably, and returns `ctor(s(a), x_1 .. x_n)`; it is checked as a
  declared function at depth zero;
- each `f` in `fns(a)` is checked as a declared function whose leading `inout` parameters are the
  fields; a `let` field is never an assignment target, a moved place or an `inout` argument
  (`immutable`); a field is named only by its bare name inside `fns(a)` and later initializers, and
  any other access, a field projection on a value of `Actor(a)` included, is `actor-isolation`;
- the parameters of each `f` after the fields are by-value (`actor-parameter-mode`), and each of
  their types and `f`'s result type satisfies `Transfer` (`actor-crossing`), so no `Actor(_)`
  crosses a call;
- `actor-new(a, e*)` checks `e*` as `[S-CALL]` checks by-value arguments of `init(a)`, has type
  `Actor(a)` and the summary of that call, and is not a constant expression; the constructor is no
  function value;
- `actor-call(e0, f, e*)` requires `e0 : Actor(a)` and `f` in `fns(a)`, checks `e0` and then `e*`
  as by-value arguments of `f` after the fields, has `f`'s result type, and has `f`'s call summary
  with the `suspend` facet;
- inside `fns(a)`, a call of `g` in `fns(a)` written without a handle is the ordinary call
  `call(g, args; ; local(x_1) .. local(x_n))` in the same turn;
- `a` has no type parameters, no conformance has head `Actor(a)`, and a function of `fns(a)` is
  not a function value, since its leading parameters are `inout`.

`[S-MARK]` `mark(tau, children)` checks its retained children in written order without
imposing the rejected operator's operand or result constraints. It has the expected type,
joins the children's summaries and sets `U = true`; the mark itself introduces no
authority. The checker may continue locally, but security, query-safety,
and compatibility consumers must report the unknown top.

`[S-CONFORM]` `C` is well formed when, for every conformance `c`:

- ownership: the program declares `c`'s head datatype, `c`'s interface, or a nominal
  datatype written directly as one of `c`'s interface arguments after aliases expand
  (standard types, intrinsics and prelude interfaces are not program-declared, and a type
  parameter or a standard container around a program type owns nothing);
- coherence: no other conformance has `c`'s head and interface and interface arguments
  that unify with `c`'s once the two are renamed apart;
- matching: every requirement `r` of `c`'s interface maps to exactly one function `f`
  whose type parameters are `c`'s and whose parameter names after the receiver, parameter
  types, parameter modes and result type equal `r`'s with `Self := head(params(c))` and the
  interface's parameters `:= args(c)`, and whose inferred authority is a subset of `r`'s
  ceiling (an absent ceiling is empty); every parameter `r` types as a function is lent
  for the call, in `r` and in `f` alike;
- no other function is attached to `c`.

`[S-ENTAIL]` `Gamma |- tau : i<sigma*>` holds by exactly one of:

- (bound) `tau` is a type parameter `alpha` and `(alpha : i<sigma*>)` is in `Gamma`;
- (conformance) `tau = h(tau_1 .. tau_n)`, `c` is the conformance with head `h` and
  interface `i` whose arguments instantiate to `sigma*` under
  `theta = [params(c) := tau_1 .. tau_n]`, every structural bound of `c` holds of its
  argument under `[S-TRAITS]` judged from `c`'s own module, and
  `Gamma |- theta(beta) : j<theta(rho*)>` for every interface bound `(beta : j<rho*>)` of
  `c`. No part of the judgment depends on the module that asks.

`[S-DERIVE]` When the program contains `std.json`, its interface `Json` has, besides the
conformances `std.json` declares for the standard types, one derived conformance for each
struct or enum `d` that is not a resource or opaque and is declared in a module importing
`std.json`. Its head is `d`, each parameter of `d` carries `d`'s declared bounds and the
interface bound `Json`, and its functions are the codec `std.json` would have `d` write
by hand (`[E-DERIVE]`). The derived set is the greatest set `D` of such conformances in
which, for every member, every field and payload type `tau` of `d` has
`Gamma_d |- tau : Json` by `[S-ENTAIL]` with `D` in `C`, where `Gamma_d` binds `d`'s
parameters to their bounds; a type that refers to itself therefore holds unless some
other part refuses it. Derived conformances satisfy `[S-CONFORM]`: the program declares
`d`, and no conformance to `Json` is written outside `std.json`. A requirement of an
interface `std.json` declares whose parameters do not include `Self` is called only
inside `std.json`, through the one bound in scope that supplies it, and has that bound's
type as `Self`.

Coherence under `[S-CONFORM]` makes the conformance unique. A call to a function with
interface bounds requires `[S-ENTAIL]` for each instantiated bound, with every type argument
the bound names settled where the call is written. A function with an interface bound is
not a value. A requirement call `r(e0, e*)` where `e0 : alpha` and `(alpha : i<sigma*>)` is in
`Gamma` has `r`'s signature with `Self := alpha` and `i`'s parameters `:= sigma*`; its
summary is `r`'s ceiling as supplied authority with every behavior facet, because the
implementation it reaches is chosen by the caller's type argument.

`[S-BINDING]` A `binding` item `b` is well formed when its header has exactly one each of
`abi c`, `trust` in {trusted-native, opaque-native}, `affinity` in {any, loader}, `twin` and
`error`, and each `resource R cleanup "symbol"`, optionally ending `transfer yes`, names a
distinct `R`. Each of its functions
`f` has exactly one each of `symbol`, `returns` in {value, status, size-or-error, handle,
nullable-handle}, `callbacks` and `reentrancy none`, and its signature agrees with `returns`. The C arguments of `f` number at most
eight, at most two of them floating: a scalar and a `read String` or resource are one, a
`read Bytes` or `inout Bytes` is two, a callback is two, its thunk and then its context. `inout`
appears only on `Bytes`. A function parameter is a callback only when `callbacks p via n abort
a` names it, once, and then `n` is the index of its context; its own parameters and result are
scalars or nothing. Every `uses` row names declared effects. A resource parameter is `read`. A refusal is `unsupported-boundary`
with the reason `shape`, `aggregate-by-value` or `callback-context`, or a named clause
error. `b` introduces the wrappers of its declaration: a struct and a value of its name, a
linear handle resource with a `close` for each `resource` clause, which is task-bound and so
lacks `Transfer` unless its clause ends `transfer yes`, when it has `Transfer` and moves between
tasks as `[S-SPAWN]` and `[R-SEND]` move a resource, and one function per declared
function whose first parameter is the value, whose body is a `[P-NATIVE]` step guarded by the
driver's answer, and whose evidence is `{trusted-native via b.f}` (`opaque-native` under that
trust).

`[S-COMPONENT]` A `component` item is well formed when it has exactly one `world` of the form
`package:namespace/world`, distinct member names, and signatures whose types are numbers,
`Bool`, `String`, `Bytes`, `List`, `Option`, `Result`, tuples and its own resources. A
function type in a signature is `unsupported-boundary` with the reason `import-kind`, and any
other type is the reason `shape`. The item introduces the wrappers of its declaration: a
struct and a value of its name, a linear instance, one function per declared function whose
first parameter is the instance, a linear resource with a `close` and its methods for each
declared resource, the instance and every resource task-bound and so without `Transfer`, and `instantiate`, which takes one callable per import held to that import's
row. It introduces no effect.

`[S-USES]` A declared function's `uses` clause, in canonical spelling, is its ceiling `C(f)`,
an absent clause being empty. The authority projection of the function's own summary, its
`A` with forwarded positions left symbolic, must be contained in `C(f)` (`missing-effect`). A
function that is not public must write exactly that projection (`dead-effect` and
`wrong-effects` otherwise); a public function may write more, which reserves it. Every
clause must name its set rolled up, a namespace in place of all its children
(`uncanonical-effects`); its order is not judged, because a set has none, and `wzi fmt` sorts it
([ADR-0213](../decisions/0213-ten-corrections-close-the-m3-records-audit.md)). An interface requirement's clause
is a ceiling of the same kind, checked at each conformance (`[S-CONFORM]`). The wrappers a
`binding` or `component` declaration generates are not judged: a binding function's summary
is its contract's row by `[S-BINDING]`, and a component wrapper's is the union of its imports'
rows by `[S-COMPONENT]`. A call of a known function joins the callee's summary, not its
ceiling (`[G-SUMMARY]`); a public function that flows as a value is held to its ceiling
(`[S-CLOSURE]`).

`[S-AMBIENT]` Every module belongs to one package, the root package or a dependency
([ADR-0194](../decisions/0194-ambient-is-checked-where-a-package-boundary-is.md)). `ambient` is
a nominal authority id that no primitive carries. A public function whose ceiling holds
`ambient` has `ambient` in its own `A`, so every call of it carries `ambient` into the caller's
summary. At launch, `[E-ROOT]` checks the effects of reached ambient operations for unscoped
coverage.
A public function of a dependency's module whose summary has a nonempty `amb` (`[G-SUMMARY]`),
whether through its own body, a private callee, a cleanup, or a function value it creates,
stores, returns or passes, must have `ambient` in its declared ceiling. Without it, once the
ceiling is rolled up and contains the inferred authority, the function is rejected
(`ambient-across-boundary`). Functions of the root package, private
functions and a body that holds a hole are not judged.

### 2.3 Total auxiliary functions

`[S-FREE]` `FV` is defined structurally over every term: a place contributes its root and
the free variables of index values; a binder removes names from its following body; a
closure removes parameters and local binders; every other form is the union of its
immediate children. `spawn` and `scope` are ordinary children. Pattern guards, assertion
messages, defaults, and interpolation expressions are children after elaboration.

`[S-READS]` `Reads` is the analogous structural function returning the places a term may
access. `read(p)`, `move(p)`, `loan(p)`, a place argument `p` and an assignment target `p`
contribute `p` plus the places read in its indices, so a write counts as an access of its
target. A closure value contributes every place its body, and every closure written in it,
accesses through a capture; but when that value is nonescaping, an escaping closure written
in it contributes the whole of every binding it captures, since creating it copies them
(`[S-CLOSURE]`). All immediate children of calls, guards, assertions, scopes, and
spawn thunks are visited. This definition is total because `[G-TERM]` has no residual
case.

`[S-OVERLAP]` Two places with one root overlap unless, at the first position where their
paths differ, both select a field and the fields are distinct; so a place overlaps every place
it is a prefix of, and two indices into the same collection always overlap, literal or not,
because an index is a value and the relation does not evaluate one to decide whether a
program is legal ([spec/05](../spec/05-functions.md)). Different roots do not overlap. Index expressions
are evaluated before this relation is asked.

`[S-CLEANUP-PLAN]` `cleanup(v, tau)` is a sequence of leaf calls:

- resource value: `[Close[d](v)]`;
- tuple/constructor fields: concatenate field plans in reverse field order;
- list/deque: concatenate element plans back-to-front;
- map: concatenate value plans in reverse insertion order; keys need no plan;
- option/result: the present payload plan;
- moved leaf, scalar, set, function, task handle, channel, or actor handle: empty; the result
  no `join` took belongs to the task's scope and `[R-SCOPE]` closes it, and an actor's state is
  cleaned by `[R-ACTOR-RETIRE]`.

Plans contain values, not places. Taking a plan from a place marks those leaves moved, so
the plan cannot run twice. A term that owns, abandons or may unwind a linear value of type `tau`
joins the summaries of the possible closes for that type. This static traversal also visits
the result type of each `Task` it encounters, accounting for the scope's possible result
cleanup even though the handle's runtime plan is empty. A primitive that forwards cleanup
of a type parameter (`send`, `receive`, `join`) contributes it through `Q` at its call.
A term that owns, abandons or may unwind a value whose type holds
`Actor(a)` also joins the summary of every `Close[d]` that `cleanup(-, s(a))` can reach, through
the actor types `s(a)` holds in turn: the least fixed point over the program's actors.
A generic function's `Q` positions are exactly the type parameters whose instantiated
cleanup this traversal can include.

---

## 3. Primitive relation

`[P-PURE]` A pure primitive step is `delta(b, values, read-values, inout-values) =
(value, inout-values')` or `panic(message)`. `delta` is closed by the generated inventory
and these family definitions:

- numeric conversion, integer arithmetic in `Int` and every `Fixed(k)` with its trapping,
  checked, wrapping and saturating families, finite-float arithmetic, total float
  equality/order, raw IEEE arithmetic in its own width with a canonical NaN result,
  `to_bits`/`from_bits`/`total_key`, shifts, and the bit operators `& | ^ ~ << >>` use the
  exact domains, trap messages and exceptional cases in [spec/03](../spec/03-types.md);
- structural display/equality/order/hash recurse left-to-right over the type declaration;
  `Desc(x)` reverses only ordering; sorting is stable and key order is fixed by
  [spec/10](../spec/10-traits.md);
- `reversed(r)` is `stride(r)`, and `pow(b, n)` is the product of `n` copies of `b` by the
  trapping `Int` multiplication (`1` for `n = 0`); `checked_pow` answers `None` where that
  product leaves `Int`, `num.wrapping_pow` answers it modulo the width and
  `num.saturating_pow` at the nearer bound, with `n` a `Uint32`;
- collection primitives operate on the insertion-ordered sequences in `[G-VALUE]` with
  the bounds, return types, ownership transfer, and out-of-range behavior in
  [spec/03](../spec/03-types.md);
- string primitives operate on Unicode scalar values except explicitly named byte
  operations, exactly as [spec/08](../spec/08-strings.md) defines;
- `Option`/`Result` queries inspect their constructor; an invalid `unwrap` panics;
- the `Fault` accessors read the fault `[R-DOMAIN-FAIL]` builds: `kind` is its kind,
  `message` the primary's message, `report` the text the root renders for the same failure
  ([spec/07](../spec/07-errors.md#fault)), `summary` the first line of that report, `site`
  the failure's `path:line:column`, `restarts` the restart count, and `suppressed` the faults
  of the failures suppressed on the primary in order, where a suppressed cancellation
  contributes the faults suppressed on it and a termination contributes none, each with the
  same restart count; `message`, `summary`, `report` and `site` are redacted by
  `[P-SECRET]`, and `propagate` is defined by `[R-DOMAIN-FAIL]`;
- `panic(s)` produces `panic(s)` and no ordinary value.

These chapters define algorithms and exceptional cases, not implementation latitude. For
example, a map's keys are returned in insertion order and `fs.list_dir` is not in this
pure relation.

`[P-BYTES]` Byte primitives are pure steps over `bytes(o_0 ... o_(n-1))`:

- `index(bytes, i)` is `fixed(u8, o_i)` when `0 <= i < n` and otherwise panics with the
  index message of [spec/03](../spec/03-types.md#what-a-panic-says); `get` answers
  `None` instead. A range index whose bounds lie in `0..=n` and do not cross is the contiguous
  subsequence they select, and any other range panics with spec/03's slice message, the length
  in octets. A list's range index is the same with elements for octets. `text.byte_slice(r)` is
  the same over `encode_utf8(text)`, answering the text those octets encode; a bound inside a
  character panics with spec/03's `byte_slice` message.
- An assignment through `p.index(i)` replaces exactly octet `i`; through `p.index(range)`
  it replaces the selected subsequence with the assigned octets, whose count may differ, and
  through a list's range with the assigned elements the same way.
  `push`, `concat` and `to_bytes` append or build octets in order.
- `read_T_E(at)` is `Some` of the value whose two's-complement pattern (integer `T`) or
  IEEE bit pattern (raw `T`) the `width(T)` octets starting at `at` encode in byte order
  `E`, and `None` when `at < 0` or `at + width(T) > n`. `write_T_E(at, v)` replaces those
  octets with the encoding of `v` or, when they do not fit, panics with
  `write of {width} bytes at {at} is out of bounds (length {n})`;
  `push_T_E(v)` appends it. Raw bits are transported exactly.
- `encode_utf8(s)` is the UTF-8 octets of `s`. `decode_utf8(bytes)` is `Ok(s)` exactly
  when the octets are well-formed UTF-8 and `s` is the text they encode; otherwise it is
  `Err(Utf8Error(at))`, where `at` is the length of the longest prefix that is a
  sequence of complete well-formed UTF-8 characters.
- Equality and order compare octet sequences lexicographically; hashing is over the
  octets.

Value semantics are the whole contract. An implementation may represent a slice as a
window over its source's storage and separate shared storage before a write, provided
every value keeps exactly the octets this relation gives it. How much storage a slice
retains and how many octets a separating write copies are cost observations
([design/memory.md](../design/memory.md#cost-model)), not part of the relation.

`[P-DRIVER]` A driver request is one of:

```text
stdout(octets) | flush | stderr(text) | is-terminal(stream)
args | env(name)
fs-read(path) | fs-write(path, text) | fs-exists(path) | fs-list(path)
fs-read-bytes(path) | fs-write-bytes(path, octets)
fs-open-dir(parent?, path, bounds) | fs-read-file(dir, path) | fs-write-file(dir, path, octets)
fs-list-dir(dir, path) | fs-open(dir, path, mode) | fs-create-private(dir, path)
fs-read(file, max) | fs-write(file, octets) | fs-sync(file) | fs-lock(file)
fs-file-stat(file) | fs-stat(dir, path, follow) | fs-canonical(dir?, path, follow)
fs-mkdir(dir, path, all)
fs-remove(dir, path, file | dir | tree) | fs-replace(dir, path, octets, expected?)
fs-rename(dir, from, to) | fs-close(handle)
env-vars | revoke(revoker) | native(call, digest)
now | monotonic | entropy | secret-bytes(count) | exit(code)
submit(op) | complete(block) | abandon(op) | signal
process-spawn(spec) | process-close(handle) | process-identity(child)
process-liveness(id) | process-terminate(id)
net-shutdown(socket) | net-close(handle)
op ::= sleep(milliseconds) | stdin | stdin-read(count, until?)
     | pipe-read(pipe, max) | pipe-write(pipe, octets) | child-wait(child)
     | net-connect(host, port, private) | net-listen(host, port) | net-accept(listener) | net-read(socket, max) | net-write(socket, octets)
choose(runnable-task-ids, event)
```

`submit(op)` answers a fresh operation id and `complete(block)` answers the completions of
submitted, unabandoned operations, each exactly once; with `block`, it answers at least one
when an outstanding operation can still complete. Only simulation knows that none can, as for
an accept no scripted peer will claim or a read on a connection nobody writes, and then it
answers none; a production driver cannot know it, since a real peer may always act, and keeps
waiting. Whether an outstanding operation can still complete is driver state the machine reads
without a request, so it is current when a close wakes a parked peer. Every wait on the host is
an `op`: the task
submits it and parks (`WaitReason::Host`), and no host request parks a task any other way. The
scheduler calls `complete(false)` once per scheduling turn while `ready` is nonempty and
`complete(true)` when `ready` is empty and an operation is outstanding, and a task whose operation completes is
appended to `ready` and resumes only when `[R-SCHEDULE]` chooses it, so each completion that
wakes a task is followed by one `choose` decision, also when that task is the only one; with
`ready` empty and none outstanding, or a `complete(true)` that answers nothing followed by a
`signal` that answers none, the stuck-machine rules of section 6 apply. A task that
retires or is cancelled while parked issues `abandon(op)`; when the machine finishes, the
operations `[R-DEADLOCK]` left cleanups parked on are abandoned in the order they were submitted;
and a completion for an abandoned
operation is dropped; so is the completion of a task cancelled where it resumes, and a dropped
`stdin` or `stdin-read` completion puts each of its octets back into standard input where it was
read: after the octets read before it that are back too and ahead of every octet read after it, so
standard input comes back in the order it was read, whatever order the dropping tasks resume in,
also when one read took octets a dropped read had put back and octets no read had taken.
Simulation scripts completions per operation id from its world, records `submit` and each
completion as trace events, and a scripted fault may shorten, fail or delay one.

A path in a request is a sequence of octets. `now` answers the wall clock, which a host may adjust;
`monotonic` answers the milliseconds since the run began, which never decrease, and a completed
`sleep(n)` advances by at least `n`; they are two requests so a replay records which clock was
read. `signal` answers the host signal sent since the last call, `interrupt` or `terminate`, or
none. The scheduler asks once per turn and when a blocked `complete(true)` returns with nothing
completed; simulation scripts signals by virtual time, and a blocked `complete(true)` advances
virtual time to the first one due.

`D --request/reply--> D'` is a transition of the chosen driver mode. Production permits
the host reply of the declared type. Simulation is a total function of its initial world,
seed, schedule strategy, and scripted faults, and each reply it gives, a scripted fault's
included, is a reply of the declared type. Every request and reply appends one indexed
trace event. Every write (`fs-write-file`, `fs-write`, `fs-replace` and the ambient text and
byte writes) records only the octet count for its payload. The event for `secret-bytes`
records the count and the mark `<redacted>`. Replay requires byte-equal events and the recorded chosen task. The first
difference is the replay divergence. Finishing before or after the recording is also a
divergence. The declared limits `L` and `max_memory` both belong to the recording.
Replay refuses a different value of either before execution.

The shipped runtime's target driver is not a mode of that relation: it has no simulation,
no trace and no replay, and Core gives it no reply type. Core claims only its request
vocabulary, which is closed and reads neither the environment, a filesystem root nor the
wall clock
([ADR-0199](../decisions/0199-two-drivers-two-budgets-one-deferred-output.md)):

```text
stdout(text) | stderr(text)
close(handle) | submit(ring-op) | complete | cancel(ticket)
monotonic | spawn(image) | bootstrap
```

and three rules over it. `complete` reports at most one completion per call. `cancel` of a
pending ticket removes it and reports it once as cancelled. A handle with a pending
operation is not closed. Every implementer states which families it serves; a family it
does not serve is refused by name, never answered with a default.

`[P-HOST]` Guest mapping is exact:

- a stdout or stderr request that fails, a `flush` included, panics with spec/03's message for its
  stream and never the host's message; a reader that has gone is such a failure, and the run's
  cleanup runs as for any panic. `print` appends `"\n"`, while `eprint` does not;
- standard output is one octet stream `ω`: `io.write(s)` and `io.write_bytes(b)` make it `ω·s` and
  `ω·b` exactly, and `print(s)` is `io.write(s ++ "\n")`; `flush` delivers what the host holds and
  leaves `ω` as it is, and the end of a run flushes: when that flush fails, a run that had
  succeeded fails with spec/03's standard-output message
  ([ADR-0215](../decisions/0215-standard-output-and-input-are-exact-byte-streams.md));
- standard input is one octet stream `σ` that both reads consume, each parked on its `op` and
  taking from `σ` when it completes. `stdin` takes `σ` up to and
  including its first LF, or to its end, removes one CR/LF line ending, returns `Ok(None)` when `σ`
  is empty, `Ok(Some(line))` for a line that is UTF-8, and `Err(Utf8Error(at))` otherwise, `at` the
  offset of the line's first byte that is not. Either read
  whose operation fails panics with spec/03's standard-input message. `io.read_bytes(n)` panics for `n < 0`
  with spec/03's `read_bytes` message ([ADR-0215](../decisions/0215-standard-output-and-input-are-exact-byte-streams.md))
  before it submits `stdin-read(n)`, returns an empty `Some` for `n = 0`, returns `None` when `σ` is empty, and
  otherwise returns `Some(take(k, σ))` and leaves `drop(k, σ)`, where `k` is `n`, or the smaller count, at least
  one, of a scripted fault that shortens the operation; so it returns fewer than `n` octets only when `σ` ends or
  a fault shortens it. `io.read_until(b, n)` submits `stdin-read(n, b)` and is `io.read_bytes(n)` that also stops
  after the first `b` it takes: its `k` is the smaller of that count and one past the offset of the first `b` in
  `σ`, and a negative `n` panics with spec/03's `read_until` message. No fault shortens a `stdin` line;
- each `Console` form of these calls is its ambient form after the `io.Console` use is recorded
  (`[P-CAP]`);
- filesystem errors map to `NotFound(path)`, `PermissionDenied(path)`, or
  `Other("{path}: {host-message}")`. Ambient writes mutate only on success. A file holds octets,
  `fs-read-bytes` returns them exactly, and `fs-read` of octets that are not UTF-8 is an
  `Other` error;
- `fs-replace` with no expectation creates exclusively. With a precondition it compares the
  final entry's kind, size, modification time, identity and read-only flag before checking
  writability and again just before rename. The destination must be a regular file or
  absent for creation. Neither form follows a final link. A mismatched regular file
  gives `Changed` before publication. The comparison and rename are separate operations.
  `Unsynced` means publication succeeded and cleanup or directory synchronization could
  not be confirmed;
- `list_dir` returns immediate basenames only, excludes `.`/`..`, and sorts by String
  order;
- `fs-canonical(dir, path, follow)` answers where `path` leads beneath `dir`, every link
  followed and every `.` and `..` resolved, as the names below `dir` joined by `/`, or `.`
  for `dir` itself; it is `NotFound` when nothing is there. With `follow` false, a path that
  ends in a name resolves only what precedes it, which must be a directory, and keeps that
  name as written whether or not it exists. A resolution that leaves `dir` is refused as
  every request beneath a directory is, with `Denied`. Without `dir` the answer is an
  absolute host path, a `..` at the root stays at the root, and a resolution the host
  refuses is `PermissionDenied`;
- `is-terminal(stream)` answers whether standard input, output or error is a terminal;
  simulation answers from its world, `false` for a stream the world does not name;
- sleep rejects negative values, parks on `submit(sleep(n))`, and advances simulated time to the
  completion's due time; `monotonic` advances with it;
- a host error maps by its kind: `NotFound` and `PermissionDenied` to the variants of that name,
  `Unsupported` to `Unsupported(path)` or `Unsupported(what)`, which carries no host message, and
  any other to `Other`; a path that is not UTF-8 is `Unsupported` where the host cannot name it, and
  a listed name that is not valid Unicode makes the whole listing `Unsupported`;
- `interrupt` makes the root unwind with its cleanup and terminate with code 130 as `exit(130)`
  does; `terminate` cancels the root, which unwinds with its cleanup and fails as a cancellation;
  a second `interrupt` before the first is taken ends the host process with code 130;
- `pipe-read(pipe, max)` completes with at most `max` octets and the empty sequence at end of
  file; `pipe-write(pipe, octets)` completes with the count accepted, which may be fewer than
  given; `child-wait(child)` completes with `Exited(code)` or `Signaled(signal)`; a failed
  process call maps to `NotFound`, `PermissionDenied` or `Other("{what}: {host-message}")`;
- `net-read(socket, max)` and `net-write(socket, octets)` complete as the pipe operations do; `net-connect`
  completes with a socket or the failure `NotFound` (the name did not resolve), `Refused`, `TimedOut`,
  `Other("{what}: {host-message}")` or `Denied`; `net-accept` completes with the next connection;
- random integer maps one entropy word into the inclusive bounds with
  `low + entropy mod (high - low + 1)`, and panics with spec/03's `random.int` message, drawing
  nothing, when `low > high`;
  random float is finite in `[0, 1)`; entropy and scheduler draws use independent streams;
- `secret-bytes(n)` answers exactly `n` octets for `0 <= n <= 1048576` and panics outside that
  range; the simulation answers them from a stream of its own, independent of the entropy
  and scheduler streams, and production from the host's secure source, never from a seed;
- `exit(n)` accepts exactly `0 <= n <= 255`, records the request, and produces
  `terminate(n)`; another integer panics without requesting exit.

`[P-NATIVE]` A binding call `b.f(v*)` is two steps. The first is the driver request
`native("b.f", d)`, where `d` is the digest of the argument values: the reply is `library` under
production and `twin` under simulation, a `ScriptedFault` on `native:b.f` panics, and `twin` for a
binding with `twin none` panics with `native-twin-none`. On `twin` the wrapper's result is the
twin function's, except that a `handle` or `nullable-handle` function's twin returns the raw handle,
which the wrapper maps as it maps the library's, and a resource argument reaches the twin as its handle. On `library` the second step checks the arguments against the contract (each
integer of its declared width, a `String` without NUL, a handle open and non-null, no binding call
already running, the loading thread when `affinity loader`), lends each `read Bytes` and `inout
Bytes` as a copy with its length, calls the symbol through the shape table with the callback as a
thunk and a context, and checks the result against the contract (a `size-or-error` value within
the length of its first `inout Bytes`, a `handle` that is not null, a retained callback). A
violated check panics `native contract violated: ...`. A C error value is mapped by `returns` to
`Err(E.from_code(c))`, never a panic. Inside the call every thunk entry is `[R-DIRTY]`, and its
failure is raised at this step's site on return. The step is not a checkpoint and not a park, and
is defined alike on the bytecode VM and as native code. Under production, before the entry
runs, the launch opens and hashes the library of each binding that code the entry can call
reaches, and only those a `native:` grant names under a restricted launch. It looks up
their symbols, and refuses with
`native-unlocked`, `native-library-invalid`, `native-digest-mismatch` or
`native-symbol-missing` ([spec/15](../spec/15-foreign-boundaries.md)); like a restricted
launch's refusal, that happens outside this relation. A binding's `trust` class names its entry
in `E` and grants nothing.

`[P-CAP]` A capability is a value of a sealed nominal that only its minting function
builds: `Caps`, `process.Runner`, `fs.Dir`, `fs.File`, `env.Vars`, `time.Clock`, `random.Source`,
`secrets.Source`, `net.Host`, `io.Console`, `Delegated<C>` and `Revoker`. A directory or file carries a driver handle
number, the rights `{read, write}` it was narrowed to, and the revoker identities between
it and the root; handle and revoker numbers come from per-run counters, so replay is
byte-equal. Every capability-taking primitive checks, in the same step as its driver
request and with no suspension between them, that (1) the value holds the right the
primitive needs, (2) no revoker on its chain is closed, and (3) a path argument is relative
and has no `..` and, on Windows, names no device (`CON`, `NUL`, `com1`, with or without an
extension); a failed check answers `Err(Denied(operation, required, granted, enforcer))` and
issues no request. The message of a `Denial` reads "the capability you hold does not include
`required`; it holds `granted`", where `required` is a right (`fs.read`) and a path goes in
`operation`. `fs-lock` needs the write right. A narrowing that opens a handle (`fs-open-dir`) is one
request and one trace event. A scoped bound is opened on the first narrowing under it and
retained for the run: every later narrowing resolves beneath that handle, never the name
again. `env.only`, `time.clock`, `random.source`, `secrets.source`, `io.console`,
`delegate`, `receive` and `revocable` issue none, and `revoke` issues `revoke(revoker)` the
first time only. The delegable capabilities are `Caps`, `process.Runner`, `fs.Dir`,
`env.Vars`, `time.Clock`, `random.Source`, `secrets.Source`, `net.Host` and `io.Console`; an
`fs.File` is a resource that moves between tasks instead. For a delegable `C`, `delegate(c)`
is `ctor(Delegated, c)`, holding `c` unchanged, and `receive(d)` is the capability `d` holds;
`Delegated<C>` has only `Transfer` (`[S-TRAITS]`). The driver answers `Escape` for a path that leaves its directory through
a link and `Unsupported` where it cannot give beneath-resolution; both map to `Denied`
with the enforcers `HostEnforcement` and `Unsupported`. A file read returns at most `max`
octets and the empty sequence at end of file; a write answers the count accepted. Closing a
file issues `fs-close` once. A directory handle is reference-counted: the driver releases it,
with no request and no trace event, when the last copy of the value drops. `fs-create-private`
creates a file only its owner can open: mode 0600 on Unix, and on Windows a protected
DACL of one entry for the caller, set at creation; a host that cannot do that answers
`Unsupported`. `env-vars` lists, and traces, only the names the capability may see, leaving out
any name that is not valid Unicode, since no `String` names it and no `env.get` reaches it; it
has no failure. `env.vars(caps)` sees every name when the root holds `env` without a bound, the
names of its `env` bound when it has one, and none when it holds neither. `env.get(vars, name)`
of a name `vars` does not admit answers `None` and issues no request.

`[P-COMPONENT]` `instantiate(c, g_1 ... g_n)` of a component `c` with imports `i_1 ... i_n`,
each `g_k` a function or closure, reads the artifact of `c`, checks its sha256 against the lock
and then checks its world. It yields a fresh instance `m` whose store holds `g_1 ... g_n` and
nothing else when the artifact imports exactly `i_1 ... i_n`, exports exactly the declared
functions and methods at their declared canonical ABI types, and uses no asynchronous option;
otherwise it panics before any guest instruction runs, as `component-import-denied`,
`component-world-mismatch`, `component-digest-mismatch`, `component-unlocked` or
`unsupported-boundary`. A call `f(m, vs)` converts `vs` by the canonical ABI, consuming each
`own` and lending each `borrow` for the call, runs the guest, answers every import call
`i_k(ws)` by an `[R-DIRTY]` entry of `g_k`, and yields the converted result. A call is not a
checkpoint, and `m` is not re-entered while it runs. A trap in the guest yields
`component-trap`, drops the store of `m`, closes the resources `m` owns, and no later call of
`m` succeeds. An entry that yields a panic or a resource limit `r` traps the guest, and the
call yields `r` itself. `close(m)` drops the store, and closing a resource of `m` runs its
destructor once.

`[P-NET]` A `net.Host` is a sealed value `(name, rights, chain, ports, private)`.
`net.host(caps, name)` builds it without a request. For each of `connect` and `listen`,
`ports` holds the union of the ports granted for that name and right. An unscoped grant
covers every name and port. A scoped grant without a port grants only connections.
`rights` contains each right with at least one admitted port. For a name, `private` holds
only the ports of matching `net.connect:private@name` grants, all ports when such a grant
omits the port. No other grant adds to this set. `net.host(host, port)` keeps the chain,
intersects each set with `{port}` and retains only the rights that still admit a port.
Either form answers `Err(Denied)` when no right remains. `net.connect(host, port)`
and `net.listen(host, port)` check, in the step that submits their request, that the
right is held, that no revoker on the chain is closed and that `ports` admits `port`; a failure
answers `Err(Denied)` and issues no request. A socket or listener keeps the chain of the host it
came from, and `accept`, `read`, `write` and `shutdown_write` on it answer `Err(Denied)` once a
revoker on that chain is closed. A host spelled as an address `a` (`net.host` of a
name that parses as one) admits exactly `a`. A name refuses link-local, unspecified, shared
carrier-grade, multicast, reserved and local-use NAT64 addresses. It admits loopback and
private addresses only for a connection whose port belongs to `private`. An embedded IPv4
address is judged by the IPv4 address it carries under
[the network rules](../spec/13-effects.md). `net-connect(host, port, port in private)`
resolves the name to its candidate addresses (one, when `host` is an address), refuses with
`Denied(address)` if the host admits none of them or any is refused, before any connection is
attempted, connects to the candidates in order, and admits the peer address it reached, closing
the connection and refusing if the peer is not admitted. Resolution happens at every
`net-connect`, so a name that answers differently is checked on each answer. `net-listen`
applies the same admission to the address it binds and answers the port it bound, which is
the requested port unless that was 0. A socket or listener is a resource: closing it issues
`net-close(handle)` once, and a close discards the pending operations on the handle. `net-read`
completes with at most `max` octets and the empty sequence at end of stream; `net-write`
completes with the count accepted. `net.Host`, `net.Listener` and `net.Socket` come from per-run
handle counters, so replay is byte-equal. Simulation also connects a program to itself: a
`net-connect` that reaches a port the program listens on, at the listener's address or, for a
listener on its family's unspecified address, at a loopback one, completes with a socket and
leaves the other end waiting at that listener. A `net-accept` answers the connection that reached
its listener first: a connection of the program's own reaches it when its `net-connect` completes,
and a scripted client once the accept has waited the client's delay. An accept that fails or is
abandoned takes no connection, which waits for the next accept. Each end's `net-read` parks until
the other end's next `net-write` completes and then answers at most those octets, or answers the
empty sequence once the other end has shut down its writes or closed; a `net-write` after this
end's `net-shutdown` or the other end's close fails. A `net-listen` at an endpoint the world
scripts a server for fails, so no endpoint is both, and a port is free again once the listener or
connection holding it closes; with none free, `net-listen` on port 0 fails with `AddrInUse` and a
connection with `AddrNotAvailable`. The simulated host does not model the rest of a real one: a
read never merges two writes, a peer that closes with unread octets gives the end of stream rather
than a reset, the first write after the peer closed fails where a real host usually accepts one
more, buffers are unbounded so two tasks that each write much before reading never block, and a
listener on an unspecified address hears only its own family, where a Linux host also accepts IPv4
on `::`.

`[P-PROCESS]` A `process.Runner` is a sealed value `(bound, restricted, r)`, and
`process.runner(caps)` builds it without a request: `bound` is the set of executables the
root's `process` bounds name (`--allow process:<executable>`), `restricted` holds when the
root's `process` is bounded or absent, and `r` is a fresh runner identity from a per-run
counter, so a copy of a runner is the same runner and each call mints another
([ADR-0186](../decisions/0186-a-child-process-runs-with-host-authority-and-the-launch-says-so.md),
[ADR-0203](../decisions/0203-eight-corrections-close-the-m2-audit.md)). Each runner `r` has a
set `children(r)` of live children, each with the identity `process.identity` recorded for it,
if any; it is empty when `r` is minted.

- `process.spawn(runner, command)` answers `Err(Denied)` and issues no request when
  `restricted` holds and the command's executable, compared as written, is not in `bound`.
  Otherwise it issues `process-spawn(spec)` and, on success, adds the child to `children(r)`
  and yields a `process.Child` resource holding the child's handle and the handles of the
  streams the command piped. `take_stdin`, `take_stdout` and `take_stderr` move one pipe out
  of the child, and answer `None` once it is taken.
- `process.identity(child)` issues `process-identity(child)`, records the identity the
  driver answers against that child, and yields it as a `process.Identity`.
- `process.liveness(runner, id)` and `process.terminate(runner, id)` check, in the step that
  would submit their request, that `id` equals in all three fields the recorded identity of a
  child in `children(r)`. A failed check answers `Err(Denied)`, whose denial grants only the
  processes this runner started, and issues no request; an `Identity` is an ordinary record
  any program can build, and this check is what stops one from naming a stranger. Otherwise
  they issue `process-liveness(id)` or `process-terminate(id)`, which answer as `[P-HOST]`
  maps them.
- `close(child)` removes the child, with its identity, from `children`, and issues
  `process-close` for its handle and for each pipe handle still in it; closing a taken pipe
  issues `process-close` for that handle once. `read`, `write` and `wait` park on
  `pipe-read`, `pipe-write` and `child-wait` as `[P-HOST]` states. `wait` takes the child by
  value and writes nothing back, so once it finishes, whatever its outcome, the child is an
  argument remainder of the primitive (`[R-CALL]`) and is closed as `close(child)` is: it
  leaves `children(r)`, and `liveness` and `terminate` on its identity answer `Err(Denied)`.

Premise (`assumed`): a child runs with the host's authority, not the runner's. No rule of
this relation confines what a child does, so a claim about a program that starts children
holds only as far as the host isolates them; a restricted launch that permits `process` says
so on stderr before the entry runs (`unconfined-child`).

`[P-SECRET]` A secret is a value of the sealed nominal `Secret`, which holds a sequence of
octets and is `Copy` and `Transfer`, with no `Eq`, `Ord`, `Hash`, `Data` or `Json` bound.
`secrets.token(n)` is the unpadded URL-safe base64 (RFC 4648 section 5) of the `n` octets
`secret-bytes(n)` answers, `secrets.bytes(n)` holds them, and `secrets.int(low, high)` is
the least `low + w mod (high - low + 1)` over the 64-bit little-endian words `w` of successive
`secret-bytes(8)` replies that fall below the largest multiple of `high - low + 1` that
fits in 2^64, and panics like `random.int` when `low > high`. `secrets.wrap` and `secrets.wrap_bytes` hold the octets of a `String` or
`Bytes`; `secrets.expose` is `Ok` of the `String` those octets decode to and otherwise
`Err(Utf8Error(at))` by the rule of `decode_utf8`; `secrets.expose_bytes` is the octets.
`secrets.equal(a, b)` is true exactly when the octet sequences are equal, and the work it
does is a function of the longer length only. A secret is shown as `<redacted>` by every
rule that renders a value. `==`, `!=` and the other comparisons on a type that holds one
are rejected, and the diagnostic of `==` names `secrets.equal`. Where the last reference to
a secret ends, its octets become zero. A panic message, and so every text derived from it,
replaces each occurrence of a remembered secret text with `<redacted>`, the longest text
first. The run remembers a set of at most 1,024 distinct texts of at least 12
octets each, at most 1,048,576 octets altogether. `secrets.wrap` adds its input and
`secrets.expose` its successful output. An insertion that would exceed either bound
replaces the set with a permanent state that replaces each whole diagnostic string
of at least 12 octets with `<redacted>`. Octets given to `wrap_bytes` or taken by
`expose_bytes` are not remembered.

---

## 4. Total surface elaboration

Elaboration is a total function `E(Psurface) = Pcore`. It runs after parsing, name/type
resolution, overload selection, effect inference, and linear checking. A failed source
node becomes `mark(expected-type, retained-children)`, and a hole `mark(t, [])` with the
type `t` its use gave it, `Never` in every part nothing gave; a successful checked node has
exactly one row below. Recovery children are checked but never make a rejected program
executable.

`[E-ROOT]` A launch is open when its flags hold no `--allow` and no `--deny-all`, and
restricted otherwise ([ADR-0187](../decisions/0187-host-modes-are-launch-flags-and-an-audit-is-a-run-report.md)).
The host derives `Reach` from the verified image's entry
([ADR-0237](../decisions/0237-a-launch-is-derived-from-the-verified-image-it-runs.md)).
`wizir::reach` follows references to code from reached bodies, including stored callables,
closures, constants, defaults and the closes of resources the reached code can produce.
It collects the effects of reached host operations, which ones are ambient, and the reached
native bindings. A source row alone, including the `ambient` marker of `[S-AMBIENT]`,
contributes no launch grant.

An open launch permits every effect. A restricted launch permits an effect when an unscoped
grant, or the effect of a scoped grant, covers it in the effect tree (`fs` covers
`fs.read`), so `--deny-all` with no `--allow` permits none. A reached effect without
coverage, or a reached ambient effect covered only by a scoped grant, refuses the launch
before the entry runs. The host names each such effect. A scoped bound limits a capability,
and an ambient operation carries none. The host also refuses the launch if a reached
binding has no `--allow native:<module>.<binding>` grant or a `native:` grant names no reached
binding. It names each unmatched grant and each ungranted binding with its class. An open
launch opens every reached binding. A restricted launch opens and announces the granted
bindings with their declared classes (`unconfined-native`). A `native:` grant admits a binding
and adds no effect to the root
([ADR-0212](../decisions/0212-a-restricted-launch-names-every-native-binding-it-runs.md)).
A `wzi test` launch checks the union of the selected blocks' reach and must be admitted
before any block runs.

`fn main(caps: Caps)` receives the root an admitted launch makes. It holds the reached
effects as a sorted set, with bounds derived from any scoped grants that cover those effects
([spec/09](../spec/09-modules.md)). An open launch has no bounds. A `test "name" (caps: Caps)` block
elaborates to `let caps: Caps = <root of this block>` before its body, where the root is
made the same way from the block's own reach. The form with no parameter is
unchanged and no other expression makes a `Caps`. `--audit` decorates the driver to record
admissions; it changes what is observed, never what is permitted, and is outside this
relation.

`[E-PROGRAM]` Imports resolve to module ids and disappear; a bare import binds its last
path segment exactly as the same import written with that `as` name. Modules flatten into nominal
ids, each module keeping the package it belongs to (`[S-AMBIENT]`). Struct/resource/enum declarations populate `Delta`; opacity affects static access,
not runtime layout. An actor declaration populates `Act`, adds `s(a)` to `Delta`, and adds
`init(a)` and `fns(a)` to `F` (`[S-ACTOR]`).
Functions populate `F`; tests become named roots; effects become
nominal ids; constants populate `K` with the checker's acyclic dependency order. Generic
calls substitute inferred/explicit type arguments and bounds before Core, so every runtime
body is a typed instance. Derived traits become `[P-PURE]` operations. No user dispatch
remains. Interfaces populate `I` and conformances populate `C`; both are static and leave
no runtime value. A `conform` item's functions populate `F` like any function. A call
through an interface bound elaborates by `[E-REQUIRE]`.

`[E-REQUIRE]` In an instance whose type arguments are closed, a requirement call
`r(e0, e*)` on a parameter `alpha` bound to `i<sigma*>` elaborates to
`call(f[theta], E(e0), E(e*))`, where `c` is the conformance `[S-ENTAIL]` selects for
`theta(alpha) : i<theta(sigma*)>`, `f` is `c`'s function for `r`, and `theta` maps `c`'s
parameters to the head's arguments. `[S-CONFORM]` makes `c` unique, so no user dispatch
remains, and the call is an ordinary `[R-CALL]`. How a backend reaches `f` is not part of
the relation: the backends pass a call's conformances after its arguments and call the
implementation the conformance names, and must agree with this elaboration.

`[E-DERIVE]` A derived conformance's functions elaborate as written functions do. For a
struct `d(f_1: tau_1 .. f_n: tau_n)` with external names `k_1 .. k_n` (a field's
`as "key"`, or its name), `encode(v, out)` is the sequence `open_object(out)`,
`member(out, k_i, v.f_i)` for `i` in order, `close_object(out)`, where `member` writes
nothing for a `None`, and
`decode(doc, at)` reads `fields(doc, at, "d")`, then `field(fields, k_i)` at `tau_i` for
each `i` in order, and returns `d(f_1: .., f_n: ..)`; any `Err` is returned at once, as
`try` does. For an enum, `encode` matches the variant and writes `open_variant(out,
"V")`, then `null`, the one payload, an array of the payloads, or an object of the
labels' external names, then `close_object(out)`; `decode` reads `tagged(doc, at, "d")`
and matches the variant name, reading the payload in the same form, and an unknown name
is `refuse`. `absent(at)` is `missing(at)` and `emits_null()` is `false`. Every call above
is an ordinary call of a public `std.json` function or, through a bound, an
`[E-REQUIRE]` requirement call; no reflection or encoding setting remains.

`[E-TYPE]` A path type becomes its resolved nominal/intrinsic type, with `Int64` as `Int`
and `Byte` as `Fixed(u8)`; `T?` becomes `Option<T>`; tuples map componentwise; a function
type maps componentwise and takes the row `[G-TYPE]` assigns to its position, a written
row resolving to its canonical authority set; a missing or rejected node becomes `Error`.
Type arguments are already complete and direct.

`[E-PATTERN]` Missing patterns become `_`; wildcard recovery arguments elaborate then are
discarded; resolved binding/constructor paths become `bind`/`ctor`; tuple, literal, range,
and `or` patterns map componentwise. Labels, on a struct or on a labeled enum variant,
reorder constructor fields into declaration order before Core, and a label written alone
is the binding of that field; a terminal `..` supplies wildcards.

`[E-PLACE]` A resolved local name denotes `local(x)`. A resolved field or index whose base
is a place extends it with `.field(i)` or `.index(E(index))`; index expressions elaborate
once, left-to-right. Assignment targets and `&` arguments require this place form. In a
value position, a place of type `tau` becomes `read(p)` when `Copy(tau)` and `move(p)`
otherwise. `Copy(tau)` is asked of the type as the definition writes it, under its own
bounds, and not of its instance: a `resource T` place is moved at every instance, a channel
or a function value included. Constants, functions, constructors, temporaries, and fields or indices rooted
in temporaries are expressions, not places.
A graph domain (`Arena`, `Graph`, `Handle` and `Link`) is ordinary prelude data, and its
`insert`, `remove`, `get` and constructors are ordinary prelude calls. An index `d[h]` of an
`Arena` place `p` reached through fields alone is the place
`p.field(values).index(call(slot_of, E(h), read(p.field(tag)), read(p.field(marks)), s)).field(0)`,
the handle evaluated first: the prelude's `slot_of` answers the slot `h` names while its tag,
slot and generation match the domain, and otherwise panics naming the place `s`, the base
as written and its type. `g[n]` and `g[l]` of a `Graph` are the same through
`p.field(nodes)` and, by `link_slot_of`, `p.field(links)`. `for q in d` over an `Arena` is
`for q in call(entries, E(d))`.
For a `read` argument, a linear binding or field path through a binding instead becomes
`loan(p)` without a move; every other expression becomes `owned_read(E(e))`. The caller
owns this temporary until the call's outcome is delivered. A default supplied to a read
parameter follows the same rule. No borrowed value type is introduced.

`[E-EXPR]` Every lowered expression variant maps as follows:

| Surface/lowered form | Core result |
| --- | --- |
| missing, `???`, refused operator | `mark(type, retained-children)`: a hole has the type its use gave it, with `Never` in every part nothing gave, and no children, while a missing node and an operator refusal carry the expected type and the refusal preserves its operands for local checking |
| integer literal | `integer` in `Int`, or `fixed(k, n)` in the domain its context selects; the checker has proved `n` fits |
| float literal | the finite `Float` value, or `raw(w, bits)` rounded once into the width its context selects |
| Boolean | the corresponding value |
| interpolated string | left-to-right `show/format` primitive calls joined as a string |
| resolved name | `[E-PLACE]`, constant force, function closure, builtin, or constructor |
| field / index | `[E-PLACE]` when place-rooted; otherwise `field(E(base), i)` / `index(E(base), E(index))`; a field of a temporary of linear type is `block(bind x = E(base), E(local(x).field(i)))`, and a callable field called on any temporary is `block(bind x = E(base), call(read(local(x).field(i)), E(args)))`, which lends it to the call; what the field does not take of the temporary is released when that block ends ([ADR-0209](../decisions/0209-observable-cleanup-is-lexical.md)) |
| optional field/call | one `match` on the receiver: `None => None`, `Some(x) => Some(...)`, or `Some(x) => ...` when the member is itself an `Option`, which the chain flattens ([spec/03](../spec/03-types.md)); a receiver of linear type that is a place `p` is borrowed, not moved: its indices are bound first, then `if(is_some(loan(p)), Some(...), None)` with `p.field(0)` in the receiver's place |
| method call | the resolved call with receiver inserted as argument zero; a call through an interface bound is `[E-REQUIRE]` |
| call | `call` or `primitive`; labels/defaults reorder/fill arguments; read arguments follow `[E-PLACE]`; `&` arguments become places; a labeled variant's constructor takes the struct construction rules and becomes `ctor` in declaration order |
| struct update `T(..b, f: e, ...)` | `block` that binds a fresh `x = E(b)`, then binds each replacement `E(e)` left to right, then builds `ctor` in field order from the replacements and `move(local(x).field(i))` or `read(local(x).field(i))` for each kept field; replaced fields are never linear, so no old value needs cleanup |
| range | `range(E(start), E(end), inclusive)` |
| unary / ordinary binary | `unary` / `binary` with left-to-right operands, in the operands' numeric domain for arithmetic and bit operators |
| ordering chain `e1 op1 e2 ... opn en` | nested binds joined by `if`: bind `x1 = E(e1)` and `x2 = E(e2)`, then `if(binary(op1, x1, x2), rest, false)`, where `rest` binds `x3 = E(e3)` and tests `op2` on `x2, x3` the same way, ending in `true`; each operand is evaluated at most once, left to right, and none after a false comparison |
| `&&`, `||` | `if(left, right/true, false/right)` with one evaluation of left |
| `??` | `match(left) { Some(x) => x, None => right }` |
| `if`, `match` | the corresponding Core term; absent `else` is `()` |
| `if let q = e { a } else { b }` | `match(E(e)) { E(q) => E(a), _ => E(b) }`; an absent `else` is `()`; the checker rejects a `q` that matches every value (`irrefutable-let-pattern`) |
| block | `block` with `()` as an absent tail |
| closure | `closure` with the exact capture list and summary |
| `try e` | `match(E(e)) { Ok(x) => x, Err(y) => return(Err(c(y))) }`, where `c(y)` is `y` when the propagated error type is written as the function's, compared before an instance's type arguments substitute, and otherwise the call of `convert` from the one `ConvertsTo` conformance `[S-ENTAIL]` selects for the closed types (a requirement call by `[E-REQUIRE]` for a type parameter), made only on the `Err` path |
| `return`, `break`, `continue` | the corresponding signal term; bare return carries `()` |
| `spawn e` | `spawn(closure-thunk(E(e)))` |
| actor construction `A(args)` | `actor-new(a, E(args))`, labels reordered into `init(a)`'s parameter order |
| actor call `h.f(args)` or `f(h, args)`, `f` in `fns(a)` | `actor-call(E(h), f, E(args))` |
| a field `x_i` inside `fns(a)` | the place `local(x_i)` |
| `scope` | `scope(E(body))` |
| `supervise p? { e }` | `supervise(E(p)?, closure-thunk(E(e)))`: the body is a no-argument closure, as a `spawn` operand is |
| list, map, tuple | componentwise constructors in written order |

`[E-STMT]` `let`/`var` become `bind`; plain/compound assignment becomes one assignment
whose old value is read exactly once for the compound operation; a destructuring assignment
`(p_1, ..., p_n) = e` becomes a `block` that binds fresh `x_1 ... x_n` by the tuple pattern
from `E(e)` and then assigns each `x_i` to `p_i` from left to right, so the right side is
whole before any target is written
([ADR-0022](../decisions/0022-shortcuts.md)); an expression statement
becomes `evaluate`; `assert c, m` becomes `if(c, (), panic(m))`, with the compiler's
standard comparison message when absent. The three loop surfaces elaborate explicitly:

```text
for q in xs { body }        => loop(iterate(q, E(xs)), E(body))
while c { body }            => loop(pretest(E(c)), E(body))
while let q = e { body }    => loop(infinite, match(E(e)) { E(q) => E(body), _ => break })
loop { body }               => loop(infinite, E(body))
```

The Core loop kind records control intent and does not retain the surface keyword. A
`while let` evaluates `e` once per pass, its body follows the loop-body rules, and its
pattern must be refutable, as for `if let`.

A function declared inside a body is refused (`local-named-function`) and recovers as
`bind(immutable, bind(f), mark(Fn(params -> result), [E(defaults*), E(body)]))`: its name
stays bound for the code after it, its body is checked with its parameters bound, and the
mark sets `U` (`[S-MARK]`), so the program never runs.

`[E-SUGAR]` Collection literals/constructors, UFCS, constructor shorthand, bare variants,
explicit type application, defaults, and formatting specs have no residual runtime
choice: the checker records their resolved target/field/type/format data and elaboration
copies that data into the Core term. A formatter change cannot affect this relation.

---

## 5. Sequential transition relation

Write `M -> M'` for one machine step and `t: <control, frames>` for the selected task.

### 5.1 Evaluation order

`[R-CONTEXT]` Evaluation contexts are left-to-right:

```text
E ::= []
    | tuple(v*, E, e*) | ctor(d,c,v*,E,e*) | list(v*,E,e*)
    | map((v,v)*,(E,e),(e,e)*) | map((v,v)*,(v,E),(e,e)*)
    | unary(op,E) | binary(op,E,e) | binary(op,v,E)
    | field(E,i) | index(E,e) | index(v,E) | range(E,e,k) | range(v,E,k)
    | if(E,e,e) | match(E,arms)
    | call(E,e*;ra*;p*) | call(k,v*,E,e*;ra*;p*)
    | call(k,e*;ra*,owned_read(E),ra*;p*)
    | primitive(b,v*,E,e*;ra*;p*)
    | primitive(b,e*;ra*,owned_read(E),ra*;p*)
    | return(E) | loop(iterate(q,E),e) | loop(pretest(E),e)
    | spawn(E-thunk only at child start)
    | actor-new(a,v*,E,e*) | actor-call(E,f,e*) | actor-call(v,f,v*,E,e*)
```

Blocks evaluate statements in order and then their tail. Guards run only after their
pattern succeeds, in arm order. Short-circuit operators and `try` are already control
terms. Place indices are evaluated when a place argument/target is reached, after all
earlier written arguments. These contexts are the complete evaluation-order definition.
Here `k` is a resolved declaration or evaluated callable, and `ra` is a read argument.
Only the next unevaluated argument in written order selects a context, regardless of its
mode group. Reaching `loan(p)` establishes the loan without producing an owned value;
reaching `owned_read(v)` retains `v` in the caller's typed temporary owner until the call
finishes. Recovery marks have no runtime context or reduction.

Each linear value in a `v` position is owned by the evaluation context until the local
reduction transfers it into the result, a callee frame, or an explicit destination. The
elaboration gives such values typed context-owner places in evaluation order. They are
ordinary linear owners even though source code did not bind them; transferring a child
clears its place before establishing the parent owner.

`[R-LOCAL]` Replacing `E[e]` by `E[e']` performs the unique local reduction. Constructors
become values when all children are values. `closure(f, captures)` becomes
`closure(f, env, S)`, whose `env` holds, in capture order, a copy of each captured value or,
for a nonescaping closure, the cell of a captured `var` (`[S-CLOSURE]`), and whose `S` is the
summary the checker recorded; a spawn thunk and a `supervise` body are not reduced here but
by `[R-SPAWN]` and `[R-SUPERVISE]`. `read(p)` copies its semantic value;
`move(p)` takes it and writes the internal hole marker. Field/index/range and pure
primitive results follow `[P-PURE]`. A primitive panic becomes `deliver(panic)`.

`[R-MAP]` A fully evaluated map literal inserts its pairs in source order using structural
hash/equality. A later equal key replaces the stored key and value without changing the
first insertion position. The displaced values form context-owned explicit abandonments
in collision order. Before delivering the map, their cleanup plans run in reverse order.
The map remains a pending owned result; if a displaced-value cleanup fails, its plan runs
before that failure propagates.

`[R-CONTROL]` `if(true,a,b) -> a`, `if(false,a,b) -> b`. A match chooses the first arm
whose pattern succeeds and guard evaluates true, extends the environment with its
bindings in written order, abandons by `[R-DROP]` every linear part its wildcards matched, at any depth and
including what a `..` leaves, as one sequence in reverse structural order (the order
`[S-CLEANUP-PLAN]` gives the value with the bound parts removed), and evaluates the body. A `bind` statement, a parameter, a loop binder
and a closure parameter abandon what their wildcards match in the same way when they
bind, before the code after them runs. `return`, `break`, and `continue` become their signal.
`loop(iterate(q, xs), body)` obtains the next item in the iterable's specified order,
binds it, and runs the body. The loop holds a non-linear `xs` until it ends, and the binder
holds its item, a copy of a non-linear element, until that iteration ends. A body value or
`continue` consumes one loop-back-edge fuel unit, checks cancellation, and advances. `break` returns `()`;
`return`/panic/resource-limit/cancel/terminate propagate. `bytes(o_0 ... o_(n-1))` yields
`fixed(u8, o_0)` through `fixed(u8, o_(n-1))` in octet order. An inclusive range at `Int.MAX` finishes after
yielding it without incrementing. For `stride(r)`, where `r` holds the start `s`, the end `e` and
`inclusive`, the loop yields `e` and then each value down to `s` when `e` is not below `s` and `inclusive`
holds, the same values from `e - 1` when `e` is above `s` and `inclusive` does not, and
nothing otherwise; its last value `s` ends it without decrementing, so it terminates at
`Int.MIN`.

`loop(pretest(c), body)` evaluates `c` before the first pass. `false` returns `()`;
`true` evaluates the body. A body value or `continue` consumes one loop-back-edge fuel
unit, checks cancellation, and evaluates `c` again. `loop(infinite, body)` starts the body
immediately; a body value or `continue` consumes that same fuel unit and starts the next
pass. In either kind, `break` returns `()` and other abrupt signals propagate. Cleanup of
scopes left by any signal follows `[R-CLEAN]` and `[R-UNWIND]` before the signal reaches
the enclosing loop frame.

### 5.2 Calls, constants, and writeback

`[R-CALL]` Evaluate the callee and arguments in written order. A read loan keeps its
caller-owned place live; an evaluated `owned_read` argument or default acquires a caller
temporary owner outside the callee frame. Failure during any later argument retires those
temporaries and previously acquired by-value argument owners in reverse acquisition
order. A by-value argument's owner is acquired when the argument is evaluated, also when it
moves an older binding's value, so it retires before every owner older than the call. Read
loans themselves have no cleanup owner. After callee, value arguments and
defaults are values and place indices are fixed:

1. check every inout place left-to-right; then, left-to-right, take each place whose type is
   not `Copy`, leaving a hole, and copy each `Copy` place's value into the call, leaving the
   place unchanged, as spec/05's call-by-value-result says; a place an argument made invalid, such as an index now out of range, panics at
   its check, before any place is taken, and the evaluated arguments enter structural
   cleanup, so nothing is written back;
2. allocate a frame with value parameters, non-owning read parameters, the taken or copied inout values,
   locals, return site, writeback places, and its static cleanup plan; read parameters are
   excluded from that plan;
3. perform the admission transition below, then evaluate the body if admitted;
4. on ordinary `value(v)` or `return(v)`, clean remaining local linear leaves, put the
   final inout parameters back left-to-right, retire the frame and its permit, then retire
   read temporaries in reverse acquisition order and deliver `v`;
5. on break/continue escaping the frame, produce a panic (static checking prevents this);
6. on panic/resource-limit/cancel/terminate, do not write back: a copied place still holds the
   value it had at step 1, and the taken values are owned by this frame, whose
   structural cleanup closes them before the caller's frame builds its plans. Release the
   read loans and retire caller-owned read temporaries after the callee's cleanup.

A successful result stays owned until the caller's read-temporary cleanup finishes. If
that cleanup fails, remaining read temporaries and any undelivered linear result are
cleaned before the failure propagates. Normal return, refused entry, panic, cancellation,
resource-limit and termination never transfer a read argument's cleanup to the callee.

Admission occurs after step 2, when the call owns its transferred arguments. At task
count `d`, a guest function or closure call passes depth admission iff `d < L`. On success
increment the count and attach one permit to its semantic owner. Otherwise produce
`resource-limit("guest-call-depth", L, u64(d) + 1, task, site, callee, stack, [])`, execute
no body and follow step 6. A refused argument-cleanup owner has no permit and does not
decrement the count. It may omit unused callee locals but must retain transferred values
and their ordered cleanup plan. A successful permit retires exactly once with its frame,
after cleanup and the normal return/writeback transition, or after abnormal cleanup.
If frame storage is refused after depth admission, the body never starts.
Release the depth permit and unwind the transferred arguments in the same order
as for a depth refusal.

A pre-transfer checkpoint delivers already-pending cancellation or scope failure first.
Once ownership transfers, admission and entry fuel accounting are atomic before any new
body instruction or yield. Refusal begins unwind with the resource-limit primary. An
admitted call whose entry exhausts fuel yields at its body continuation and retains its
permit. Later signals obey the existing shield and primary/suppressed rules. Native
summaries and transfers must preserve this transition, even if computation is elided.

Main, each separately selected test, and a standalone host function entry use this same
admission from count zero; limit zero refuses attempted depth one without a body. Each
active REPL entry has one root permit; retained locals alone hold none between entries.
Failed execution cannot resume a partially failed call. A fresh host execution may reuse
compiled source, never failed owners or consumed resources.

Blocks, loops/back-edges, primitive/constructor calls and synthetic constant/default
evaluation do not charge guest calls. Named/UFCS calls, function values and closures do.
An inline or guarded-return native summary preserves its semantic call's admission and
release. Yield, park, resume and native/VM transfer move the same permits without charging
again or restarting guest code. Implicit compiler-invoked close entry is exempt and always
admissible, without increment/decrement. Explicit close and ordinary helper calls inside
any close use the normal rule, with no fresh cleanup allowance. Existing guest permits
remain occupied until retirement; remaining structural cleanup continues after a helper
refusal. Excluding the implicit close entry deliberately allows a helper to consume one
remaining ordinary slot; it does not guarantee arbitrary cleanup success or termination.

Calling a closure first installs its captured values/cells. A primitive call owns every
by-value argument it receives. Values moved into the primitive result or an ordinary
inout writeback leave that owner; every argument remainder enters structural cleanup in
reverse parameter order before the outcome is delivered. The result remains an owned
intermediate until delivery, so a cleanup failure cleans a still-pending linear result
before propagating the failure. An inout primitive also follows steps 1, 4, and 6: a
failure outcome retains every taken value in the call owner, leaves every copied place
as it was, and performs no writeback.
Here, failure outcome means an abnormal Core signal (panic, resource-limit, cancellation,
or termination), not an ordinary `Result.Err` value returned by a primitive.
Dropping a host representation is never a Core transition. Other primitive behavior
follows `[P-PURE]`, `[P-DRIVER]`, or the concurrency rules. Function-entry fuel and
cancellation obey the atomic ownership/admission boundary above.

`[R-CONST]` Forcing an uninitialized constant evaluates dependencies in `K` order and then
its initializer in a scheduler-atomic root frame. The first value is cached. A first
panic is cached and re-raised at every later force. A contextual resource-limit cause is
neither cached as a value nor converted into a cached panic. The synthetic evaluator is
not a guest call; checked constant/default expressions still forbid user-function and
builtin calls. A recursive force is impossible in a checked program; a recovery program raises the recorded constant-cycle panic.

### 5.3 Normal structural cleanup and unwind

`[R-CLEAN]` Leaving a block/frame normally computes `[S-CLEANUP-PLAN]` for each still-live
owner in reverse ownership-acquisition order. A binding acquires ownership at its
declaration; a context-owner place acquires it when its operand becomes a value. Every
named binding holds its value until its block ends and every by-value parameter until its
function returns, whatever its type: reading, passing or destructuring a binding's `Copy` value
copies it, so the binding still holds it, and a move (`[E-PLACE]`) leaves the binding nothing
to hold
([ADR-0209](../decisions/0209-observable-cleanup-is-lexical.md)). A `read` parameter holds
nothing, and an `inout` parameter's final value goes back to its place (`[R-CALL]`). A context
owner has no binding and goes with the reduction that takes its value: into a callee frame as a
by-value parameter, released when that frame retires; lent as a `loan` or `owned_read`, released
when the call's outcome is delivered (`[R-CALL]`); into a binding or a destination as that
owner; destructured by the pattern of a `bind` or a `match` arm, consumed, each part the pattern
binds becoming that binding's and each part a wildcard matches abandoned at once
(`[R-CONTROL]`), so an arm holds what it binds until it ends; iterated by a loop, held by the
loop until it ends. A binding of a non-linear
value is an owner here too, with the empty plan, so the step that releases it is the step of
this sequence, newest first among the resources; when that release removes the last value
reaching a channel, `[R-CHANNEL]` runs the queue's plan at that point of the sequence. The task
enters `unwind(value(v), plan)`. Each plan entry invokes close with the exempt admission
of `[R-CALL]`; its guest body may consume fuel, cross the driver, spawn inside a nested
scope, or suspend. Ordinary helper calls remain budgeted. On success the original value
continues after the plan empties. The first cleanup failure replaces normal continuation;
later failures are suppressed and remaining cleanup continues under `[R-UNWIND]`. What the
normal exit carried, the block's value or a `return` value, is then an undelivered owner: its
plan runs after the remaining entries of the plan that failed, as `[R-CALL]` cleans an
undelivered result after its remaining read temporaries.

`[R-UNWIND]` An abrupt signal first cancels the children of the open scopes it leaves, which
are those opened since the innermost cleanup plan it is raised in began, then builds cleanup plans
for every still-live owner in frames from inner to outer. This includes operands already
produced by a partially evaluated expression, interleaved with bindings newest owner
first. In each frame they are the owners `[R-CLEAN]` would release there and in its order, the
non-linear bindings among them, so every exit of a block releases one sequence.
`cleanup-shield` is incremented while a plan runs, so cancel checkpoints do not replace
the active signal. A cleanup panic, resource-limit or termination is appended to the
primary signal's suppressed list, its own cleanup plan is run, and the remaining original plan continues.
A failure carries the `[R-DEADLOCK]` panic once: whatever is suppressed on one that is or already
carries it, by this or any other rule, brings no second copy, and what that copy carried is
appended in its place.
Thus one failing `close` cannot skip a later one. An admitted frame of `Close[d]` whose retiring
argument `x` is still live (`[S-CLOSE]`) binds `x` to `ctor(d, c, v*)`; its plan runs every
other owner of the frame first and then the field plans `cleanup(v_i, tau_i)` in reverse
field order, never `Close[d]` of `x`. So a failing close never closes its own argument
again, and the argument's linear fields are each cleaned exactly once. An explicit `Close[d]`
call that `[R-CALL]` refuses ran no body, so its transferred argument's plan is `Close[d]` of it
under the exempt admission, as for any refused call's argument. When the last
affected frame/scope is
quiescent, the primary signal resumes propagation. Retiring each admitted call owner
releases its permit once; exempt or refused owners release none.

`[R-DROP]` Explicit abandonment (`let _`, a wildcard, including those a terminal `..`
supplies, an unvisited part of a consuming
iterator, or a value displaced by `[R-MAP]`) invokes the same plan and transition, not a
separate destructor path. Its owner is cleared before cleanup begins, so cleanup failure
cannot cause a second cleanup of the same value. Assignment never supplies this transition
for a live linear place; `[S-BIND]` rejects that program. A binding of a non-linear value that `[R-CLEAN]`
makes an owner is released by the same transition, with the empty plan; if it held the last
value reaching a channel, the queue's plan follows it in this sequence.

---

## 6. Concurrent transition relation

### 6.1 Scheduling and checkpoints

`[R-SCHEDULE]` If no task is current, the machine sends the ordered runnable ids and
`event` to `D.choose`. The reply must name a listed id; it becomes current, is removed
from `ready`, and `event` increments. A task woken from any wait, a host completion included,
runs again only through this rule, so choosing a lone runnable task is still a decision.
Production FIFO chooses index zero. Seeded/replay
simulation follows `[P-DRIVER]`. A slice is 4,000 units of fuel: a task starts with one, and
a task whose fuel reaches zero is appended to `ready`, refuelled to a full slice, and
descheduled at its next step, except inside a constant's root frame (`[R-CONST]`) or an
`[R-DIRTY]` entry, which no scheduling decision interrupts. Each loop back-edge consumes one
unit and checks level-triggered cancellation, and each admitted function entry consumes one,
an exempt implicit close included; a refused entry consumes none. Function entries obey
`[R-CALL]`'s atomic ownership/admission boundary. Fuel is renewable scheduling state, not
the immutable depth allowance; resumption keeps a task's remaining fuel and never
re-admits an already-live semantic call. A synthetic constant or default evaluation is not a
function entry, consumes none and is no checkpoint, so what is pending waits for the next one.
A child starts with a full slice, and the root entry
`[R-SPAWN]` admitted at registration consumes one unit of it at the child's first step. Being
chosen is a suspension point: a chosen task that was not parked in an operation takes a pending
cancellation, deadlock or scope failure where it resumes, and one parked in an operation takes it
when it performs that operation again (`[R-CANCEL]`).

`[R-SPAWN]` In an open lexical scope, `spawn(thunk)` copies the checked `Copy` captures,
moves the linear `Transfer` captures out of their places into the prepared child,
allocates the least task id with its own count zero and the execution's immutable `L`,
and admits its root thunk as part of atomic task registration. Only after reservation is
the child recorded in spawn order and published in `ready`; then return `task(id)`.
The child begins evaluating the thunk without another root admission; the operand was not
evaluated in the parent. A pending child owns its reserved permit, including during
cancellation before start, and releases it once on retirement. Parent occupancy and the
inherited spawn trace do not consume child depth. This intentionally changes trace-based
ancestry accounting. Join/scope themselves charge none; parked parents retain their own
permits. Task-slot reuse starts fresh state. No total-created or live-task quota is added.
If root admission is refused, the prepared child is not recorded in the scope or
published in `ready`. Its pending capture/entry-argument owner follows `[R-CALL]`'s
refused-call cleanup, with no counted permit to acquire or release. The resource-limit
cause names the prepared child's logical identity, spawn site and thunk, with attempted
depth one. After that cleanup the cause propagates to the spawning expression through
the existing unwind, including first-primary/suppression rules inside cleanup. This path
is reachable at `L = 0`: exempt close for arguments already transferred into a refused
host entry can attempt a spawn. Neither the refused host-entry body nor child thunk runs.

`[R-JOIN]` `join` consumes the handle. Joining a retired successful task returns its result,
which moves out of the task. Otherwise the caller waits on the task and blocks, and the
task's completion wakes it. Every handle is linear and lacks `Transfer` (section 2.1), so a second join, or a
join after `[R-CANCEL-TASK]` consumed the handle, is rejected statically as a use after
move, and only the task that owns the scope ever joins. A result no join takes belongs to the scope that started
the task, and `[R-SCOPE]` closes it when that scope exits. Joining a handle whose scope
has exited panics with `joined a task after the scope that started it exited` and closes
nothing; no checked program reaches it, since a callback that would keep a handle past its scope
captures a linear value. A joiner woken into cancellation, or one whose join fails, owns any result already
delivered to it and closes it as it unwinds; one that never took the result leaves it with
the scope. A cancelled task's result is never guest-observable: `cancel` consumed its handle, or
the cancellation came from its scope's failure or from a cancellation of the joiner itself, and
the joiner receives that failure or cancellation first.

### 6.2 Scopes, failure, and cancellation

`[R-SCOPE]` Entering a scope allocates the least scope id and pushes it on its owner's open
scope stack, and every child it starts is recorded in spawn order with its result.
Ordinary body completion waits for every still-live child without cancelling it; after
every child retires, the owner marks every child handle exited, abandons the results no
join took under `[R-DROP]` in spawn order, delivers the body value, and frees the scope.
Every other exit retires the scope between its body's owners and the owners older than
it: `return`, `break`, `continue`, a failing `try`, and every `[R-UNWIND]` signal,
including the failure `[R-CHILD-FAIL]` delivers. The owners the body acquired, its non-linear
bindings among them (`[R-CLEAN]`), are cleaned first, newest first. Then the owner waits for every child to retire (an abrupt signal has
already cancelled the live ones under `[R-UNWIND]`), marks every child handle exited,
abandons the results no join took under `[R-DROP]` in spawn order, and frees the scope;
nested scopes retire innermost first. Only then are the owners live at scope entry
cleaned, newest first, when the exit leaves them too. A scope that a cleanup plan's
`close` opens delivers its children's
failures to that `close` like any scope, and `[R-UNWIND]` suppresses the resulting
failure on the primary; a failure stored by a scope the unwind retires before delivering
it is appended to the primary's suppressed list, a scope whose owner is cancelled before it was
given the failure included. A domain is the exception: when what it stores is a fault
(`[R-DOMAIN-FAIL]`), an owner that unwinds before it takes the fault drops it with everything
suppressed on it, because `supervise` contained it. What a cancelled child of the domain left
under `[R-CANCEL]` is no fault and is appended. If `[R-DEADLOCK]` fires while an
unwinding owner waits for its children, its panic is suppressed on the
primary; the results already delivered are
still abandoned at this point before the older owners are cleaned, and the scope is
*detached*: it leaves the open scope stack with its live children and the failure it stores.
Once the owner's last frame has cleaned its own owners, and before it finishes unwinding, it
retires its detached scopes one at a time in the order the unwind left them, so nested ones
innermost first. It waits for the children of each again while any task can run: one is
ready, an outstanding operation can still
complete, which a driver answers without waiting (`[P-DRIVER]`), or `[R-DEADLOCK]` would wake
another unwinding owner before it. Children that still cannot run pass, with
their results, to the next detached scope, and from the last one to the scope whose child the
owner is; that scope's owner waits for them
like its own children and receives their failures. The detached scope is freed, and a
failure it stored reaches the owner's primary as that of any scope the unwind retires does. At
the root the owner first closes the results delivered to its last detached scope while it still
holds the scope, then waits again if a close made a child runnable, and leaves the scope, with
its children, only when nothing can run at all and no delivered result is left to close.
A lexical task cannot outlive either transition, and no result is closed by any task but
its scope's owner.

`[R-CHILD-FAIL]` The first child panic, resource-limit or component trap is stored as the
scope failure, and siblings and their descendant scopes are cancelled in spawn order. A child
`[R-SPAWN]` later starts in a scope that stores a failure is marked cancelled as it is recorded, like
a sibling cancelled before it started; the `spawn` itself is still no checkpoint. The
owner is given a stored failure only at a checkpoint and only from its *reach*: the scopes it
has open that it opened since the innermost cleanup plan or unwind it is in began, or every
scope it has open when it is in neither. A domain is in no reach (`[R-DOMAIN-FAIL]`), and a
task that unwinds outside any `close` has none.

When a scope in its owner's reach stores its first failure, the owner becomes waiting on that
scope: it leaves any wait or `ready`, abandoning an outstanding host operation, and becomes
runnable again when the scope's last child retires, after that child's joiners. An owner
already waiting on a failed scope keeps that wait when a child of another of its scopes fails.
A failure stored out of reach leaves the owner where it is, its host operation included,
because the cleanup it is in may be what lets a child finish.

A checkpoint that delivers neither a deadlock nor `cancel` looks at the failed scopes in reach.
The owner unwinds with the failure of the outermost one whose children have all retired; when
none has, it becomes waiting there on the outermost one. Waiting cancels nothing: the children
of a scope nested in the failed one are cancelled when the owner's unwind begins. Each failure
not given this way reaches the primary as `[R-SCOPE]` retires its scope.

Because the machine takes one task step at a time and cancellation is level-triggered,
later sibling failures arise only from shielded cleanup and are suppressed on the first.
A child returning `Err` is an ordinary value and does not trigger this rule.

`[R-CANCEL]` A cancelled task receives `cancel` at its next suspension or fuel checkpoint.
It begins `[R-UNWIND]`. Cancelling a task marks it, then the live children of each scope it has
open, outermost scope first and in spawn order, each child before the children of its own scopes;
a task already marked is passed over. Cancelling a task parked in any wait (a send, a receive, a
join, a scope's exit, a `supervise`, an actor's line, or held under `[R-CHILD-FAIL]`), or `[R-DEADLOCK]` waking
one, removes it from that channel's or task's waiter list and appends it to `ready` in the same
step, in that marking order, so no later step hands it a payload as a waiter; it resumes at the
operation, which delivers `cancel` there unless `cleanup-shield > 0`, when it performs the
operation again and may block again. A sender still owns its value and a receiver owns a value
already delivered to it. A task awaiting an actor's reply is marked and stays parked until
`[R-REPLY]` or `[R-ACTOR-FAIL]` wakes it. A task parked on a host operation inside a shielded cleanup stays
parked. A checkpoint inside cleanup observes `cleanup-shield > 0` and
continues the cleanup. A cancellation still pending where a cleanup plan of a normal exit ends
and the shield falls to zero is delivered there, before the value that exit carries. A child that retires with `cancel(site, s*)` is no failure of its scope: the
scope swallows the cancellation, cancels no sibling, and its owner sees only a child retired.
The entries of `s*` that are not cancellations, which its shielded cleanup raised or a scope it
left had stored (`[R-SCOPE]`), are a child failure:
when the scope stores none, the first is stored under `[R-CHILD-FAIL]`, with its
sibling cancellation and the owner's wait, and the rest are suppressed on it; otherwise each is
appended to the stored failure's suppressed list. Process termination keeps its own accounting
(`[R-TERMINATE]`).

`[R-CANCEL-TASK]` `cancel(task(i))` is a checkpoint of the calling task, as closing a channel is, and then,
in one step that never suspends, consumes the handle and returns `()`. If task `i` has not
retired and is not marked, it is cancelled as `[R-CANCEL]` cancels a task, its descendants and
its wait included; otherwise nothing changes. A result `i` delivered before the step stays with
its scope, which `[R-SCOPE]` abandons at exit like any result no join took. Because a handle is
neither copied nor transferred (section 2.1) and `[S-SCOPE]` keeps it inside its scope, the
caller is the owner of the scope that started `i`, never `i` or an ancestor of it. A handle
whose scope has exited, which no checked program holds, as for `[R-JOIN]`, is marked
exited, and cancelling it changes nothing. The step asks `D` nothing: it is the caller's transition, and the observation
trace records it with the caller and `i`.

`[R-SUPERVISE]` `supervise(p?, e)` evaluates `p`, if any, to a limit `n` (`0` without a
policy; `restart(limit: n)` panics for `n < 0` or `n > 4294967295`), and is then a checkpoint. It
allocates the least scope id and pushes on its owner's open scope stack a scope marked as a domain, and starts `e` as that
scope's one child with incarnation `0` under `[R-SPAWN]`: the captures are copied or moved
as `spawn` does, the child has a fresh guest-call count, and a refused root admission is
the spawning expression's own resource-limit failure. The owner then waits for the scope to
retire its child, as `[R-SCOPE]` does for a body that completes, and the domain is left
under `[R-DOMAIN-FAIL]` or `[R-SCOPE]`. A child that returns `v` gives the value `Ok(v)` and
the scope is left under `[R-SCOPE]`.

`[R-DOMAIN-FAIL]` The failure `[R-CHILD-FAIL]` stores in a domain scope is not raised at
the owner. Once every task of the domain has retired, the child with the shielded unwind of
`[R-UNWIND]` complete and every scope it opened retired, and any task `[R-SCOPE]` passed to the
domain, the owner inspects the stored primary. A panic,
a resource-limit or a component trap applies `[R-RESTART]`; when no restart remains, the
owner leaves the domain under `[R-SCOPE]` and the expression has the value `Err(fault)`.
The fault holds the primary's kind (`Panic`, `ResourceLimit` or `ComponentTrap`), message,
site and rendered report, the
restart count, the failures suppressed on the primary as faults, and the
retained primary as `chain`; `propagate` raises that primary again with the `supervise`
site pushed on its stack. The failed stack is never resumed and no value of the failed
incarnation survives except the fault. A primary that is cancellation, termination or
deadlock is not a fault and is raised at the owner as `[R-CHILD-FAIL]` raises it. A
cancellation delivered to the owner follows `[R-CANCEL]`: it cancels the body, the domain
retires under `[R-UNWIND]`, dropping a fault it already stored (`[R-SCOPE]`), and the expression
has no value. Only the failure a child of the domain itself ends with is a fault; what a cancelled
child left is not.

`[R-RESTART]` With limit `n` and a fault whose restart count is below `n`, the owner
increments the count, starts the thunk again as a fresh child of the same domain scope as
`[R-SUPERVISE]` starts the first, a refused root admission included, with the incarnation
number advanced and its captures replaced by fresh copies of the ones
the first incarnation received (`[S-SUPERVISE]` guarantees they are not linear), and waits
again. The scope is quiescent when the next child starts, so incarnations never overlap,
and nothing the previous incarnation performed is replayed. With the count equal to `n`,
`[R-DOMAIN-FAIL]` returns the last incarnation's fault. There is no clock, window or
backoff.

`[R-DIRTY]` A foreign call holding task `t` may enter a callable `g` whose summary has no
`suspend` and no `U`. The entry runs `g` to completion as ordinary `[R-CALL]` steps of `t`,
under `t`'s guest-call count, with no scheduling decision, no `cancel` delivered at a
checkpoint, and no suspension. If `g` ends with `value(v)` the entry yields `v`. If it ends
with a panic or a resource limit `r`, the entry yields `r` to the foreign call, which returns
its declared abort value to foreign code and raises `r` at its own call site on return; no
unwind crosses the foreign frame. A deadlock or an outer scope's failure is not delivered
inside the entry, and a `g` that spawns, supervises or tries to park ends the entry with a
panic there. A cancellation requested before or during the entry is
still pending at the entry's end and is delivered at `t`'s next checkpoint.

### 6.3 Channels

`[R-CHANNEL]` `channel(n)` panics for `n < 0`; otherwise it allocates the least channel id
with capacity `n`, open, and empty FIFO structures. The channel, not a handle, owns each
queued value. A value reaches channel `i` while a binding, parameter, context owner, queue
slot, task result, closure environment or aggregate held by one of these contains
`channel(i)`; it stops reaching it only where `[R-CLEAN]`, `[R-UNWIND]` or `[R-DROP]` releases
the owner, where `[R-CALL]` cleans a primitive's argument remainder or retires a frame and with
it the closure value the frame was called through, or where an assignment overwrites it. When
the last value reaching `i` is released, `i` retires and the task performing that step abandons
the queued values in FIFO order under `[R-DROP]` as the next entries of the plan it is running,
before the entry after it; an assignment runs no plan, so they follow it directly. A release of
a value that reaches no channel has no observation, so an engine may perform it at any point
after the value's last use, or reuse its storage, without changing a run of this relation.

`[R-SEND]` A send is a checkpoint before it reads the channel, so a sender with a pending
cancellation receives `cancel` there: a producer cancelled before its channel is closed never
reaches the next sentence. Sending to a closed channel panics. If a receiver waits, the value transfers
atomically to the oldest receiver and both tasks become runnable. Otherwise, when queue
length is below capacity, append the moved value and return `()`. Otherwise enqueue the
sender with ownership of the value and block. At capacity zero only the receiver-handoff
case succeeds.

`[R-RECEIVE]` If the queue is nonempty, remove its front value; if a sender waits, move the
oldest sender's value into the newly free queue slot and wake it. Return `Some(value)`. If
the queue is empty and a rendezvous sender waits, transfer and wake it. If empty and
closed, return `None`. Otherwise enqueue the receiver and block.

`[R-CLOSE-CHANNEL]` A close is a checkpoint, then marks the channel closed; closing again succeeds. It wakes all
receivers: queued values are assigned FIFO, remaining receivers receive `None`. Waiting
senders are woken to take the closed-channel panic and still own their values. A
cancellation racing a handoff is resolved by whichever whole machine transition occurs
first, so a message is either fully transferred or remains owned by its sender. A send,
receive or join that fails or is cancelled while it holds a payload hands that payload to
its task's unwind: a sender owns its value unless the send already completed, and a
receiver owns a value already delivered to it. Closing does not retire the channel: values
still queued after a close stay until a receive takes them or `[R-CHANNEL]` retires it at the
lexical release of its last handle. Every linear payload therefore has exactly one owner and
one cleanup.

`[R-DEADLOCK]` If `result` is absent, no task is runnable/current, at least one nonretired
task is blocked, and no driver reply is pending or can arrive (`[P-DRIVER]`), the root receives panic
`every task is blocked: the program cannot make progress`. When nothing can run, each
unwinding owner parked for its own children at a scope its unwind is leaving is woken in turn,
innermost first, and its wait ends under `[R-SCOPE]`;
an owner at an ordinary scope exit, held there under `[R-CHILD-FAIL]` or not, is not unwinding
and waits like any blocked task, and an
owner blocked inside a cleanup `close` stays blocked like any task. Then a root parked in a wait
is woken and receives the panic at the operation
it waits in, or at its next step when it is held under `[R-CHILD-FAIL]`, so its unwind runs
before the machine reports. Its unwind may itself unblock cleanup work; the machine
reports only after that unwind reaches quiescence. A task in an actor's line or
awaiting its reply is blocked, and an idle actor is no task. The panic carries the wait-for graph
as data: an edge from a task in `line(i)` or `reply(i)` to actor `i`, from a serving actor to its
turn, and from a task to the channel, task or scope it waits on. Each node has at most one edge
out, and by T14 no path visits an actor twice. A root awaiting a reply is woken like a root in any
other wait, and the turn it awaited stays blocked with what it owns.

### 6.4 Process termination

`[R-TERMINATE]` The first `terminate(code)` from any task becomes `primary`. Every task is
marked globally cancelled, including the root and every turn, one admitted later too,
except that the initiating task continues
its active unwind. Open scopes cancel and wait; all tasks run shielded structural cleanup.
Later termination requests and cleanup panics or resource-limit causes are suppressed on
`primary`, retaining each typed cause. The machine finishes only when every task and scope has
retired, except a task `[R-SCOPE]` leaves blocked inside a shielded cleanup plan once nothing can
run, as it does after `[R-DEADLOCK]` in any run; that deadlock's panic is suppressed on `primary`.

`[R-MAIN]` Root `()` or `Ok(())` finishes with code 0. Root `Err(e)` finishes with code 1
and `entry-error = redact(Show(e))` by `[P-SECRET]` after root cleanup. It emits no driver stderr or exit
request. A root panic or resource-limit with no termination finishes code 1 and renders
the typed cause. For a termination primary, code is the requested code except that code
0 becomes 1 when any non-cancellation cleanup failure is attached, including a suppressed
resource-limit; an already nonzero code is preserved. Suppressed causes retain their
types and are rendered. The driver's `finish` check runs exactly once before the
result is returned. The production frontend writes an entry error to host stderr; the
compiler library returns the result as data and never terminates its host process.

---

### 6.5 Actors

An actor state is `<a, status, state, line>`: its declaration; `idle`, `serving(u, c)` while turn
`u` serves caller `c`, `failed(fault)` or `stopped`; the fields of `s(a)`, absent while a turn
holds them and after it fails; and a FIFO line of entries `(c, f, v*)`. `blocked` gains the
reasons `line(i)` and `reply(i)`. A value reaches actor `i` as `[R-CHANNEL]` defines reaching a
channel, with `actor(i)` for `channel(i)`, and also while the state of an actor in `A` contains
`actor(i)`.

`[R-ACTOR-NEW]` Once its arguments are values, `actor-new(a, v*)` calls `init(a)` with `v*` as an
ordinary `[R-CALL]` of the current task. When that call delivers the state `s`, one step allocates
the least unused actor id `i`, moves `s` into `A(i) = <a, idle, s, []>` and yields `actor(i)`. A
failure of `init(a)` is the task's own and creates no actor; its unwind cleans what was built.

`[R-ACTOR-CALL]` Once its handle and arguments are values, `actor-call(actor(i), f, v*)` in task
`c`, whose handle stays a context owner of `c` until the call's outcome is delivered, proceeds by
the status of `i`. If `failed(fault)`, `c` raises `fault`'s primary with this call's site pushed on
its stack, as `propagate` does, and its unwind cleans `v*`. If `stopped`, `c` panics with `called
an actor that has stopped`. Otherwise `(c, f, v*)` joins the end of the line, `c` becomes
`blocked(line(i))` and still owns `v*`, and if `i` is idle `[R-TURN]` follows in the same step.

`[R-TURN]` When `i` is idle and its line is not empty, its head `(c, f, v*)` leaves the line and
a turn is prepared: the least unused task id `u` with count zero and a full slice, whose root is
the call of `f` on the fields of `i` and `v*`, admitted as `[R-SPAWN]` admits a root. If admission
is refused, nothing moves: `c` resumes at its call owning `v*` with the resource-limit failure, as
a refused spawn's spawner does, `i` stays idle, and this rule applies again to the next head.
Otherwise, in the same step, the fields are taken from `i` as `[R-CALL]` takes `inout` places,
`v*` moves into `u`'s frame, `i` becomes `serving(u, c)`, `c` becomes `blocked(reply(i))`, and
`u` is appended to `ready`. `u` is a child of no scope, so only `[R-TERMINATE]` cancels it.
Admission is no `choose` decision: the line's order is the order of the steps that joined it.

`[R-REPLY]` When `u`'s root call delivers `value(v)`, after writing the fields back to `i`, `u`
retires, `v` moves to `c` as its call's outcome, `c` is appended to `ready`, `i` becomes idle,
and `[R-TURN]` follows in the same step. A `c` marked cancelled takes `cancel` at its call and its
unwind cleans `v`, as a joiner woken into cancellation does (`[R-JOIN]`).

`[R-ACTOR-FAIL]` When `u` retires with a panic, resource-limit or component-trap primary `r`,
after its shielded `[R-UNWIND]`, which by `[R-CALL]` step 6 cleaned `v*` and the taken fields, and
after every scope it opened retired, `i` becomes `failed(fault)` with `fault` built from `r` as
`[R-DOMAIN-FAIL]` builds one, restart count zero. `c` and then each line entry in FIFO order leave
their wait and are appended to `ready`, and each resumes at its call, which `[R-ACTOR-CALL]`
performs again; `c`, if marked cancelled, takes `cancel` there with `r` appended to its suppressed
list. When `u` retires with `cancel` or `terminate`, `i` becomes `stopped` and its waiters resume
the same way.

`[R-ACTOR-RETIRE]` When the last value reaching `i` is released, at the points `[R-CHANNEL]` names,
`i` leaves `A` in that step. If `i` was idle, the releasing task cleans its state as the next
entries of the plan it is running, before the entry after it, and directly after an assignment:
the fields in reverse field order, each by `cleanup(v, tau)`, and a field holding the last value
reaching an actor `j` retiring `j` by this rule at that point. A failed or stopped actor holds
nothing to clean. By T14 no task waits on `i` at this point and no turn of `i` runs, except a turn
left blocked when `[R-DEADLOCK]` reported, which keeps the fields it took.

---

## 7. Schedule independence

Core states no schedule-independence proposition. Distinct legal `choose` replies may yield
distinct observations and need not encounter the same first resource-limit or other failure.
[ADR-0182](../decisions/0182-scope-deterministic-leaves-the-language.md) removed the scope form that carried
the proposition, and M6's design decides what replaces it.

---

## 8. Stated propositions

Each statement is `specified` by the cited closed rules. T1, T2, T3, T4, T7 and T8 to T13 also
have a paper argument for the actor-free fragment in [arguments.md](arguments.md), so that
fragment is `argued` under its premises. The actor clauses and T14 have no argument, and
none has a proof artifact.

- **T1 Type soundness.** A closed well-typed Core machine either steps, finishes, or
  produces a defined panic/resource-limit/cancellation/termination; it does not require an
  undefined rule.
- **T2 Authority/capture soundness.** Every exercised primitive authority belongs to the
  call-substituted authority projection, unless `U` is true, in which case the answer is
  explicitly unknown rather than an under-approximation. `argued`.
- **T3 Value semantics.** Replacing semantic copies by COW sharing/reuse does not change a
  Core observation: values contain no guest-observable mutable location.
- **T4 Exclusivity.** A checked transition never reads the internal hole left by an
  inout call's take of a place whose type is not `Copy`; `[S-READS]`, `[S-OVERLAP]`, and
  `[S-CALL]` exclude every overlapping access to a place the call takes or copies while its
  window is open.
- **T5 Data-race freedom.** In this shipped Core (without `Shared`), two tasks never own
  access to the same mutable guest place: spawn copies `Copy` captures and moves `Transfer`
  linear ones, a capability crosses only as `[S-SPAWN]` admits it, and
  identity-owned payloads require `Transfer`, so a moved value has one owner on each side of
  the step. This proposition is `specified`, not `argued` or
  `mechanized`.
- **T6 Production preemption.** Under the production FIFO strategy, a continuously
  runnable task is selected after at most one fuel slice per runnable predecessor.
  Simulation strategies need not be fair; they are exploration strategies, not a
  liveness promise.
- **T7 Scope/termination quiescence.** A scope result, propagated failure, cancellation,
  or process result is produced only after every structural child and cleanup plan it
  owns has retired; a call on an actor yields an outcome only after its turn has retired.
  The exception is a task blocked inside a shielded cleanup plan once
  nothing can run, with every task it waits for in a scope that plan opened: `[R-SCOPE]` passes
  it, unretired, to the enclosing scope, and the root leaves it where it is, which is T11's
  exception.
- **T8 Capability safety.** (1) *Unforgeability*: every capability or handle in a
  configuration is the root `[E-ROOT]` made, the result of a minting step of `[P-CAP]`,
  `[P-NET]` or `[P-PROCESS]`, or a copy or move of one present. (2) *Monotone attenuation*: a
  minting step's result holds no right, name, port or subtree its argument lacks, and its chain
  extends its argument's. (3) *Revocation*: after a `Revoker` closes, every capability-taking
  step on a value whose chain holds it answers `Denied` and issues no request, the check and the
  request being one step. (4) *Confinement*: every capability-taking step a spawned task
  performs, with or without authority, other than the `delegate` of a capture, uses a capability or handle it received inside
  `Delegated` and unwrapped, a handle that moved into it, or one it minted from those; and a
  capability reaches a spawned task only inside `Delegated<C>`, as a value, or as the argument
  of a `delegate` the task evaluates (`[S-SPAWN]`); a supervised body is part of its owner's
  extent.
  `argued`.
- **T9 Manifest soundness.** The authority steps attributed to a call of a public function of
  a dependency package perform authority within its ceiling (`[S-USES]`) joined with what its
  forwarded arguments supply, and `ambient` is in the ceiling when any is reached through an
  ambient primitive (`[S-AMBIENT]`). `argued`.
- **T10 Linear ownership.** In every configuration reachable from a checked program, each
  linear leaf (a value of a resource datatype) that has been built and not yet retired has
  exactly one owner, and a retired one has none. An owner is a live local or context-owner
  place, a frame's taken `inout` value, a caller-owned read temporary, a call's transferred
  argument, an entry of a cleanup plan, a channel queue slot, a waiting sender, the state of an
  idle actor, a turn's taken field, a prepared
  child's captures, or a retired task's result no join took; a leaf inside an owned aggregate
  is owned through it. A leaf is retired when a constructor pattern takes it apart, when
  `[R-UNWIND]` cleans the fields of a failing close's live argument, or when a primitive
  `Close[d]` consumes it.
- **T11 Single cleanup.** No linear leaf is retired twice, and when the machine finishes,
  every linear leaf built during the run has been retired exactly once, through normal
  return, panic, resource limit, cancellation, refused admission, termination, a scope's
  results no join took, a retiring channel's queue, or a retiring actor's state. The exception is a leaf owned by a
  task still blocked inside a shielded cleanup plan when `[R-DEADLOCK]` reports, or by a task it
  waits for in a scope that plan opened, or queued
  in a channel only such a task reaches, or taken by a turn left blocked when `[R-DEADLOCK]`
  reports: cancellation cannot reach that task, `[R-SCOPE]`
  leaves it where it is, and the leaf is never retired.
- **T12 Fault containment.** Let `supervise(p?, e)` with restart limit `n` run in task `t`.
  (1) Its value is produced only when its domain scope is quiescent as T7 says, and an
  incarnation starts only when the domain holds no task. (2) A value it produces is
  `Err(fault)` exactly when the last incarnation's stored primary is a panic, a resource limit
  or a component trap after `n` restarts, and otherwise `Ok(v)` for the `v` that incarnation
  returned; any other primary, a refused admission of an incarnation's root and a
  cancellation of `t` are raised at `t` and give no value.
  (3) `[R-DOMAIN-FAIL]` is the only transition that turns a failure signal into a guest value.
  (4) Every incarnation is a fresh task whose guest-call count starts at zero and whose
  captures are copies of those the first received; at most `n` restarts happen, and a
  restart issues no driver request. (5) When `Err(fault)` is delivered, every linear leaf an
  incarnation owned has been retired or is owned outside the domain, in a channel queue, in an
  actor's state or by
  a task the domain did not start, and `fault` holds none.
- **T13 Simulation adequacy.** The production and simulation drivers are two modes of the
  one driver relation of `[P-DRIVER]` over the same machine. (1) A run of a checked program
  from an entry with fixed `L`, `max_memory` and storage representation is determined by
  the driver's replies, including `choose`, and what native libraries and component guests
  return. Both modes produce the same transitions and observation for the same inputs.
  (2) The simulation driver gives only replies of the declared types, which are the replies
  production permits, so a simulated run is a run of this relation, and a proposition that
  holds for every sequence of such replies holds of production and simulated runs alike.
  (3) A replay under the same limits and storage representation makes the same transitions,
  or reports the first divergence. The target driver is not a mode of the relation, and T13
  says nothing of it.

- **T14 Actor isolation and acyclic handles.** In every configuration reachable from a checked
  program: (1) at most one turn of each actor is live, and a field of its state is written only by
  a step of that turn; (2) the graph with an edge from actor `i` to actor `j` when `i`'s state
  holds `actor(j)` is acyclic, and no value a turn of `i` owns or reaches holds `actor(i)`, so no
  path of the wait-for graph visits an actor twice; (3) when the last value reaching `i` is
  released, no task waits on `i` and no turn of `i` is live, unless `[R-DEADLOCK]` has reported.
  The argument is ADR-0232 item 8: a handle enters an actor's state only through `init(a)`, run
  by the constructing task, and by a turn's own writes of handles its state reaches or it built,
  and `[S-ACTOR]` lets none cross a call.

Tests are conformance evidence, not proofs of these propositions.

---

## 9. Deliberate boundary

- Capability values and attenuation extend values, summaries, and `[P-DRIVER]` as
  `[P-CAP]` states for `fs`, `env`, `time`, `random` and `io`, `secrets` has `[P-SECRET]`, `net` has
  `[P-NET]` and `process` has `[P-PROCESS]`; the ambient primitives keep exercising nominal authority.
- Information flow is a separate per-value/program-counter relation under ADR-0084. No
  authority result in this Core is presented as flow evidence.
- Program limits (`nesting-limit`, `type-size-limit`, `compiler-program-limit`,
  [spec/09](../spec/09-modules.md)) are refusals of a checker profile, outside this relation:
  a program a limit refuses has no Core program, and one it admits is related as written.
- Packages, the install diff, build plugins and program identity are tooling over this
  relation. A package contributes modules and the package each belongs to (`[S-AMBIENT]`), a
  build plugin is a restricted launch under `[E-ROOT]`, and a manifest's soundness is T9, over
  the ceilings of `[S-USES]`; resolution and the install diff have no rule here.
- `Shared`, refinements, tagged strings and user trait implementations are not shipped and
  have no placeholder rule.
  Their ADR must extend this grammar and its rules before implementation can claim the gate.
