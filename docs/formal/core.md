# Wizzy Core

Wizzy Core is the executable mathematical relation for the shipped language. Given a
checked surface program and a machine configuration, the rules below determine the next
configuration or name the exact choices a runtime driver may make. No Rust behavior is
part of the definition.

Decision: [ADR-0023](../decisions/0023-theory-first.md), sequenced by
[ADR-0042](../decisions/0042-theory-sequencing.md), with the completeness gate defined by
[ADR-0085](../decisions/0085-the-core-gate-is-an-executable-relation.md). The surface
chapters remain normative for syntax and primitive data operations. The generated
[prelude inventory](../spec/prelude-inventory.md) is the closed primitive signature and
behavior table used here.

**Evidence status.** The relation and propositions T1-T7 are `specified`: every domain,
judgment, transition, and elaboration they quantify over is defined below and indexed by
[core-index.md](core-index.md). No proposition is `argued` or `mechanized`; this document
states propositions and does not claim proofs.

The relation covers the shipped compiler: modules, nominal data, generics and derived
traits, values and mutation, functions and `inout`, constants, effects and marks,
resources, scopes, tasks, channels, cancellation, panic, driver effects, and process
termination. Future capability values, `Shared`, components, information-flow labels,
refinements, tagged strings, and user trait implementations are outside this version.

---

## 1. Closed domains

All identifiers below are nominal natural numbers allocated during elaboration. Equal
printed names do not imply equal identifiers.

### 1.1 Program and types

`[G-PROGRAM]` A Core program is:

```text
P = (Delta, F, K, B, Close, entry)

Delta : nominal datatype id -> declaration
F     : function id -> function body
K     : constant id -> (initializer, dependency list)
B     : primitive id -> primitive descriptor
Close : resource datatype id -> function id
entry : function id
```

A datatype declaration fixes its type parameters, structural bounds, opacity bit,
resource bit, and ordered constructors. A one-constructor declaration is a struct. The
primitive descriptors are exactly the rows marked `primitive` in the generated inventory;
each carries its signature, nominal authority set, behavior facets, possible and
ordinary-path cleanup type-parameter positions, and deterministic-scope requirement.

`[G-TYPE]` Closed Core types are:

```text
tau ::= Int | Float | Bool | String | Unit | Never | Error
      | Tuple(tau*)
      | DataType(d, tau*)
      | List(tau) | Map(tau, tau) | Set(tau) | Deque(tau) | Heap(tau)
      | Fn(tau*; inout tau* -> tau)
      | Task(tau) | Channel(tau)
```

`Error` is recovery-only. No successfully checked program contains it. Function types are
structural in shipped source. Exact capture summaries remain attached to concrete
function values and resolved call targets, not to stored `Fn` types.

### 1.2 Capture summaries

`[G-SUMMARY]` A summary is the ADR-0080 tuple:

```text
S = (A, O, P, Q, H, U)

A : finite set of nominal authority ids
O : finite set of (authority id, ambient | captured | supplied)
P : finite set of forwarded callable/capability parameter positions
Q : finite set of type-parameter positions whose cleanup may run
H : subset of {state, suspend, nondeterministic, terminate, nonportable}
U : Boolean unknown/top bit
```

Join is componentwise union and Boolean disjunction. `top(S)` holds exactly when `U` is
true. Calling a known function substitutes actual summaries for positions in `P`, adds
cleanup summaries selected by `Q`, and joins the result. Crossing a closure boundary
changes a reachable origin's provenance to `captured`; a capability argument changes it
to `supplied`. The source `uses` projection is canonical `(A, P, Q)` authority only.
Behavior facets and `U` never disappear under projection.

### 1.3 Places, values, patterns, and terms

`[G-PLACE]` A place is second-class:

```text
p ::= local(x) | p.field(i) | p.index(v)
```

It denotes storage but is never a value, has no type constructor, and cannot be captured
as a place. Index expressions are evaluated before the place is formed.

`[G-VALUE]` Values are:

```text
v ::= integer | finite-float | Boolean | string | ()
    | tuple(v*) | ctor(d, c, v*)
    | list(v*) | map((v, v)*) | set(v*) | deque(v*) | heap(v*)
    | closure(f, rho, S) | builtin(b)
    | task(i) | channel(i)
```

Map and set sequences are insertion order. Set membership and map lookup use structural
hash/equality, but iteration uses the stored sequence. A heap sequence is its canonical
nondecreasing pop order; it is a semantic value, not an exposed backing-array layout.
`rho` captures values and internal cells; cells are machine locations and cannot occur
inside a guest value.

`[G-PATTERN]` Patterns are:

```text
q ::= _ | bind(x) | literal(v) | tuple(q*) | ctor(d, c, q*)
    | int-range(lo, hi, inclusive) | or(q+)
```

`match(q, v)` is a partial function returning bindings. It tries `or` alternatives
left-to-right, constructor and tuple fields left-to-right, and otherwise follows the
structural/literal relation. A wildcard succeeds with no bindings. Exhaustiveness is a
static requirement, so a checked match always selects an arm.

`[G-TERM]` Core terms are:

```text
e ::= v | read(p) | move(p) | mark(tau)
    | tuple(e*) | ctor(d, c, e*) | list(e*) | map((e, e)*)
    | unary(op, e) | binary(op, e, e)
    | field(e, i) | index(e, e) | range(e, e, inclusive)
    | if(e, e, e) | match(e, (q, guard?, e)+)
    | block(stmt*, e) | closure(f, captures)
    | call(e, value-args*; place-args*) | primitive(b, value-args*; place-args*)
    | return(e) | break | continue
    | loop(lk, e)
    | spawn(e) | scope(mode, e)

stmt ::= bind(immutable | mutable, q, e)
       | assign(p, e) | evaluate(e) | assert(e, e?)

lk ::= iterate(q, e) | iterate_inout(x, p) | pretest(e) | infinite

mode ::= ordinary | deterministic
```

String interpolation, optional access, `try`, UFCS, labels/defaults, compound assignment,
and collection constructor syntax elaborate into this grammar in section 4.

### 1.4 Signals and machine configuration

`[G-SIGNAL]` Abrupt results are data:

```text
r ::= value(v) | return(v) | break | continue
    | panic(message, site, stack, suppressed*)
    | cancel(site, suppressed*)
    | terminate(code, site, suppressed*)
```

`terminate` is distinct from panic. A suppressed reason retains its own kind and site.

`[G-MACHINE]` A machine configuration is:

```text
M = <P, D, T, C, N, ready, current, event, primary, result>

D       runtime-driver state
T       task id -> task state
C       channel id -> channel state
N       scope id -> scope state
ready   ordered runnable task ids
current task id or none
event   scheduler decision number
primary absent or the first process-termination signal
result  absent or {code, stdout, stderr, trace, entry-error?, failure?}
```

A task state is `<control, env, store, frames, scopes, fuel, cancel-level, cleanup-shield,
spawn-site>`. Control is `eval(e)`, `deliver(r)`, `blocked(reason)`, `unwind(r, plan)`, or
`retired(r)`. A frame is one of the evaluation contexts in section 5 or the internal
`inout-loop(p, x, body, next, length, taken?)` frame defined by `[R-FOR-INOUT]`. A scope
records its owner, children in spawn order, live count, first child failure, and whether
cancellation has begun. A channel is `<capacity, open, queue, send-waiters,
receive-waiters>`; waiter lists are FIFO.

Machine identifiers are chosen by the least unused natural number. This removes address
identity and makes allocation choices exact.

---

## 2. Static relation

### 2.1 Structural predicates

`[S-TRAITS]` `Show`, `Eq`, `Ord`, `Hash`, `Data`, and `Copy` are least fixed points over
the following equations:

- scalars have `Show`, `Eq`, `Ord`, `Data`, and `Copy`; `Int`, `Bool`, and `String` also
  have `Hash`; `Float` does not;
- tuples and transparent datatypes have a trait exactly when every reachable field has
  it, except resources have none;
- `List`, `Deque`, and `Option` follow their element; `Result` follows both parameters;
- `Map` follows key and value except it never has `Ord`; `Set` follows its element except
  it never has `Ord`; `Heap` follows its element except it never has `Ord` or `Hash`;
- `Fn`, `Task`, and `Channel` have only `Copy`;
- across its module boundary, an opaque non-resource has only `Copy`; an opaque resource
  has none;
- `Ord` implies `Eq`, `Hash` implies `Eq`, and `Data` implies `Copy`.

A public opaque non-resource is well formed only if its hidden representation satisfies
`Copy` for every substitution admitted by its declared bounds. Within the defining module,
and for a private opaque declaration everywhere it is accessible, structural modes follow
the hidden representation normally.

`Linear(tau)` holds for a resource datatype and recursively for every tuple, datatype,
list, deque, map value, option, or result that can contain a linear value. A map key and a
set element cannot be linear because both require `Hash + Copy`. `Task` and `Channel`
payloads require `Data`, so identity-owned storage cannot contain functions, task/channel
handles, or linear values.

### 2.2 Typing and ownership judgment

`[S-JUDGMENT]` The expression judgment is:

```text
Delta; Gamma; L; depth |- e : tau ; L' ! S
```

`Gamma` maps locals to `(tau, immutable | mutable | inout)`. `L` maps every structural
linear leaf place to `live`, `moved`, or `partially-moved(children)`. `depth` is the
lexically enclosing scope count in the current function/closure body. The judgment gives
the resulting ownership map and full summary.

The compositional rules below quantify over operands in written left-to-right order. Their
summaries join and each operand's output ownership state feeds the next operand.

`[S-VALUE]` A literal or constructed value has its structural type. Construction checks
arity and fields and joins operand summaries. Reading a place requires it live; it leaves
`L` unchanged when `Copy(tau)` and otherwise is a move. `move(p)` marks precisely the
selected structural leaves moved. Reconstructing a partially moved aggregate with all
missing leaves restores it to live.

`[S-BIND]` A binding checks its initializer, matches the irrefutable binding pattern, and
adds its structural leaves to `L`. Assignment requires a mutable/inout root, checks the
right side before writing, and marks the assigned aggregate live. A linear assignment
target must be the exact moved place being restored; a live target, a borrowed target, or
an ancestor with only some moved descendants is rejected rather than implicitly
abandoned. Branches join only when their live/moved shapes agree; a diverging branch does
not constrain the continuing branch.

`[S-CONTROL]` `if` requires `Bool`; `match` checks each reachable guard as `Bool` and each
body against one result type. `loop(iterate(q, xs), body)` requires `xs` to be `List`,
`Deque`, `Set`, `Map`, or `Range`; a linear iterable is consumed and each element is moved
to the binder. `loop(pretest(c), body)` requires `c : Bool`; `loop(infinite, body)` has no
entry condition. `break`, `continue`, and `return` have `Never`. A loop back-edge requires
every place declared outside it to have its entry ownership state.

`[S-FOR-INOUT]` `loop(iterate_inout(x, p), body)` requires a mutable/inout place
`p : List(tau)` and one fresh mutable binder `x : tau`. The collection value is borrowed,
not consumed; a linear element is borrowed by `x` for normal ownership checking and owned
by the active loop frame only for abnormal cleanup. Every place in `Reads(body)`, every
assignment target, and every place captured or passed by the body must not overlap `p`;
statically disjoint sibling fields remain independent. Every continuing back-edge and
normal exit restores the outer ownership map.

`[S-CLOSURE]` A closure captures `FV(body) - parameters`. A nonescaping closure may retain
ordinary captured cells in the current task. A stored/returned closure and a spawn thunk
require every capture to satisfy `Copy`; capture copies its value at creation. Concrete
closures retain exact `S`. Coercion to a structural `Fn` in a data position requires an
authority-free summary and replaces its behavior facts with `U = true`; parameter
position stays flow-sensitive while the callee only calls it.

`[S-CALL]` A resolved call checks the callee, value arguments, then inout-place index
expressions in written argument order. Labels/defaults have already selected one parameter
order. Inout places must have mutable/inout roots, be pairwise nonoverlapping, and not
overlap `Reads(callee, value-args)`. Their values are borrowed for ownership checking, not
moved. The result summary is the call-substitution operation from `[G-SUMMARY]`.

`[S-PRIMITIVE]` A primitive call uses its inventory signature and bounds. Its summary is
the descriptor's authority origins and behavior facets. Collection mutations with an
inout first parameter obey `[S-CALL]`. `panic` has `Never` but no authority facet. `exit`
has `Never`, nominal `proc`, and `terminate`.

`[S-SPAWN]` `spawn(e)` requires `depth > 0`, checks `e` as if inside a fresh closure, and
requires all captures and result type to satisfy `Copy` and `Data` respectively. It has
type `Task(tau)`. The spawned expression's summary joins the enclosing function summary.
The new task is a distinct deterministic owner.

`[S-SCOPE]` `scope(mode, e)` checks `e` at `depth + 1` and has its type and summary. For
`deterministic`, `U`, `nondeterministic`, `terminate`, `time`, and `random` are forbidden;
each concrete channel has at most one sending/closing owner and one receiving owner; all
driver operations have one owner. Unknown channel identity or structural callable
ownership is rejected. Helper parameters/returns and concrete callbacks forward identity
and owner facts.

`[S-MARK]` A recovery node has the expected type, sets `U = true`, and otherwise introduces
no authority. The checker may continue locally, but security, determinism, query-safety,
and compatibility consumers must report the unknown top.

### 2.3 Total auxiliary functions

`[S-FREE]` `FV` is defined structurally over every term: a place contributes its root and
the free variables of index values; a binder removes names from its following body; a
closure removes parameters and local binders; every other form is the union of its
immediate children. `spawn` and `scope` are ordinary children. Pattern guards, assertion
messages, defaults, and interpolation expressions are children after elaboration.

`[S-READS]` `Reads` is the analogous structural function returning places that may be
read. `read(p)` contributes `p` plus reads in indices. `move(p)` and an assignment target
contribute index reads but not the target value. A closure value contributes captured
places used by its body. All immediate children of calls, guards, assertions, scopes, and
spawn thunks are visited. This definition is total because `[G-TERM]` has no residual
case.

`[S-OVERLAP]` Two field places overlap iff either is a prefix of the other. Two indices
into the same collection are disjoint only when both are distinct literal integers;
otherwise they conservatively overlap. Different roots do not overlap. Index expressions
are evaluated before this relation is asked.

`[S-CLEANUP-PLAN]` `cleanup(v, tau)` is a sequence of leaf calls:

- resource value: `[Close[d](v)]`;
- tuple/constructor fields: concatenate field plans in reverse field order;
- list/deque: concatenate element plans back-to-front;
- map: concatenate value plans in reverse insertion order; keys need no plan;
- option/result: the present payload plan;
- moved leaf, scalar, set, function, task, or channel: empty.

Plans contain values, not places. Taking a plan from a place marks those leaves moved, so
the plan cannot run twice. A generic function's `Q` positions are exactly the type
parameters for which this function may instantiate a nonempty plan.

---

## 3. Primitive relation

`[P-PURE]` A pure primitive step is `delta(b, values, inout-values) =
(value, inout-values')` or `panic(message)`. `delta` is closed by the generated inventory
and these family definitions:

- numeric conversion, checked integer arithmetic, finite-float arithmetic, total float
  equality/order, shifts, and bit operations use the exact domains and exceptional cases
  in [spec/03](../spec/03-types.md);
- structural display/equality/order/hash recurse left-to-right over the type declaration;
  `Desc(x)` reverses only ordering; sorting is stable and key order is fixed by
  [spec/10](../spec/10-traits.md);
- collection primitives operate on the insertion-ordered sequences in `[G-VALUE]` with
  the bounds, return types, ownership transfer, and out-of-range behavior in
  [spec/03](../spec/03-types.md);
- string primitives operate on Unicode scalar values except explicitly named byte
  operations, exactly as [spec/08](../spec/08-strings.md) defines;
- `Option`/`Result` queries inspect their constructor; an invalid `unwrap` panics;
- `panic(s)` produces `panic(s)` and no ordinary value.

These chapters define algorithms and exceptional cases, not implementation latitude. For
example, a map's keys are returned in insertion order and `fs.list_dir` is not in this
pure relation.

`[P-DRIVER]` A driver request is one of:

```text
stdout(text) | stderr(text) | stdin
args | env(name)
fs-read(path) | fs-write(path, text) | fs-exists(path) | fs-list(path)
now | sleep(milliseconds) | entropy | exit(code)
choose(runnable-task-ids, event)
```

`D --request/reply--> D'` is a transition of the chosen driver mode. Production permits
the host reply of the declared type. Simulation is a total function of its initial world,
seed, schedule strategy, and scripted faults. Every request and reply appends one indexed
trace event. Replay requires byte-equal events and the recorded chosen task; the first
difference is the replay divergence. Finishing before or after the recording is also a
divergence.

`[P-HOST]` Guest mapping is exact:

- stdout/stderr failure panics; `print` appends `"\n"`, while `eprint` does not;
- stdin removes one CR/LF line ending and returns `None` at EOF;
- filesystem errors map to `NotFound(path)`, `PermissionDenied(path)`, or
  `Other("{path}: {host-message}")`; writes mutate only on success;
- `list_dir` returns immediate basenames only, excludes `.`/`..`, and sorts by String
  order;
- sleep rejects negative values and advances simulated time by the nonnegative duration;
- random integer maps one entropy word into the checked inclusive bounds with
  `low + entropy mod (high - low + 1)`;
  random float is finite in `[0, 1)`; entropy and scheduler draws use independent streams;
- `exit(n)` accepts exactly `0 <= n <= 255`, records the request, and produces
  `terminate(n)`; another integer panics without requesting exit.

The generated inventory says which operations are driver-owned, forbidden in a
deterministic scope, or constrained to a channel role.

---

## 4. Total surface elaboration

Elaboration is a total function `E(Psurface) = Pcore`. It runs after parsing, name/type
resolution, overload selection, effect inference, and linear checking. A failed source
node becomes `mark(expected-type)`; a successful checked node has exactly one row below.

`[E-PROGRAM]` Imports resolve to module ids and disappear. Modules flatten into nominal
ids. Struct/resource/enum declarations populate `Delta`; opacity affects static access,
not runtime layout. Functions populate `F`; tests become named roots; effects become
nominal ids; constants populate `K` with the checker's acyclic dependency order. Generic
calls substitute inferred/explicit type arguments and bounds before Core, so every runtime
body is a typed instance. Derived traits become `[P-PURE]` operations. No user dispatch
remains.

`[E-TYPE]` A path type becomes its resolved nominal/intrinsic type; `T?` becomes
`Option<T>`; tuples and structural functions map componentwise; a missing or rejected
effect-typed function node becomes `Error`. Type arguments are already complete and
direct.

`[E-PATTERN]` Missing patterns become `_`; wildcard recovery arguments elaborate then are
discarded; resolved binding/constructor paths become `bind`/`ctor`; tuple, literal, range,
and `or` patterns map componentwise. Labels reorder constructor fields before Core;
`..` supplies wildcards.

`[E-PLACE]` A resolved local name denotes `local(x)`. A resolved field or index whose base
is a place extends it with `.field(i)` or `.index(E(index))`; index expressions elaborate
once, left-to-right. Assignment targets and `&` arguments require this place form. In a
value position, a place of type `tau` becomes `read(p)` when `Copy(tau)` and `move(p)`
otherwise. Constants, functions, constructors, temporaries, and fields or indices rooted
in temporaries are expressions, not places.

`[E-EXPR]` Every lowered expression variant maps as follows:

| Surface/lowered form | Core result |
| --- | --- |
| missing, `???` | `mark(expected-type)` |
| integer, finite float, Boolean | the corresponding value |
| interpolated string | left-to-right `show/format` primitive calls joined as a string |
| resolved name | `[E-PLACE]`, constant force, function closure, builtin, or constructor |
| field / index | `[E-PLACE]` when place-rooted; otherwise `field(E(base), i)` / `index(E(base), E(index))` |
| optional field/call | one `match` on the receiver: `None => None`, `Some(x) => Some(...)` |
| method call | the resolved call with receiver inserted as argument zero |
| call | `call` or `primitive`; labels/defaults reorder/fill arguments; `&` arguments become places |
| range | `range(E(start), E(end), inclusive)` |
| unary / ordinary binary | `unary` / `binary` with left-to-right operands |
| `&&`, `||` | `if(left, right/true, false/right)` with one evaluation of left |
| `??` | `match(left) { Some(x) => x, None => right }` |
| `if`, `match` | the corresponding Core term; absent `else` is `()` |
| block | `block` with `()` as an absent tail |
| closure | `closure` with the exact capture list and summary |
| `try e` | `match(E(e)) { Ok(x) => x, Err(y) => return(Err(y)) }` |
| `return`, `break`, `continue` | the corresponding signal term; bare return carries `()` |
| `spawn e` | `spawn(closure-thunk(E(e)))` |
| `scope` / `scope deterministic` | `scope(ordinary/deterministic, E(body))` |
| list, map, tuple | componentwise constructors in written order |

`[E-STMT]` `let`/`var` become `bind`; plain/compound assignment becomes one assignment
whose old value is read exactly once for the compound operation; an expression statement
becomes `evaluate`; `assert c, m` becomes `if(c, (), panic(m))`, with the compiler's
standard comparison message when absent. The three loop surfaces elaborate explicitly:

```text
for q in xs { body }  => loop(iterate(q, E(xs)), E(body))
while c { body }      => loop(pretest(E(c)), E(body))
loop { body }         => loop(infinite, E(body))
```

The Core loop kind records control intent and does not retain the surface keyword.

`[E-FOR-INOUT]` Checked `for inout x in &p { body }` becomes
`loop(iterate_inout(x, E-PLACE(p)), E(body))`. The surface binder is already proven to be
one name.
All index expressions in `p` retain their written left-to-right order and are evaluated
once when the loop frame is initialized, not once per turn.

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
    | call(E,e*;p*) | call(v,v*,E,e*;p*)
    | primitive(b,v*,E,e*;p*)
    | return(E) | loop(iterate(q,E),e) | loop(pretest(E),e)
    | spawn(E-thunk only at child start)
```

Blocks evaluate statements in order and then their tail. Guards run only after their
pattern succeeds, in arm order. Short-circuit operators and `try` are already control
terms. Place indices are evaluated when a place argument/target is reached, after all
earlier written arguments. These contexts are the complete evaluation-order definition.

Each linear value in a `v` position is owned by the evaluation context until the local
reduction transfers it into the result, a callee frame, or an explicit destination. The
elaboration gives such values typed context-owner places in evaluation order. They are
ordinary linear owners even though source code did not bind them; transferring a child
clears its place before establishing the parent owner.

`[R-LOCAL]` Replacing `E[e]` by `E[e']` performs the unique local reduction. Constructors
become values when all children are values. `read(p)` copies its semantic value;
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
bindings, and evaluates the body. `return`, `break`, and `continue` become their signal.
`loop(iterate(q, xs), body)` obtains the next item in the iterable's specified order,
binds it, and runs the body. A body value or `continue` consumes one loop-back-edge fuel
unit, checks cancellation, and advances. `break` returns `()`;
`return`/panic/cancel/terminate propagate. An inclusive range at `Int.MAX` finishes after
yielding it without incrementing.

`loop(pretest(c), body)` evaluates `c` before the first pass. `false` returns `()`;
`true` evaluates the body. A body value or `continue` consumes one loop-back-edge fuel
unit, checks cancellation, and evaluates `c` again. `loop(infinite, body)` starts the body
immediately; a body value or `continue` consumes that same fuel unit and starts the next
pass. In either kind, `break` returns `()` and other abrupt signals propagate. Cleanup of
scopes left by any signal follows `[R-CLEAN]` and `[R-UNWIND]` before the signal reaches
the enclosing loop frame.

`[R-FOR-INOUT]` Initializing `loop(iterate_inout(x, p), body)` evaluates and fixes `p`
once, reads its `List` length `n`, and pushes
`inout-loop(p, x, body, 0, n, absent)`. When `next = n`, the frame returns `()`. Otherwise
it takes `p.index(next)`, leaving a hole, binds the value to `x`, records `taken`, and
evaluates `body`.

- On body value or `continue`, take the final `x`, write it to the fixed element place,
  clear `taken`, increment `next`, consume one loop-back-edge fuel unit, and repeat.
- On `break`, perform the same writeback and return `()` without incrementing.
- On `return(v)`, perform the same writeback and propagate `return(v)`.
- On panic, cancel, or terminate, perform no writeback. The taken value remains owned by
  the loop frame and enters `[R-UNWIND]`; the collection owns all untaken elements.

The static exclusivity rule makes the element hole unobservable. A COW or reuse
implementation may optimize these steps only when it preserves the semantic values of
the collection and every pre-loop copy.

### 5.2 Calls, constants, and writeback

`[R-CALL]` After callee and value arguments are values and place indices are fixed:

1. take each inout place left-to-right, leaving a hole;
2. allocate a frame with value parameters, taken inout values, locals, return site,
   writeback places, and its static cleanup plan;
3. evaluate the body;
4. on ordinary `value(v)` or `return(v)`, clean remaining local linear leaves, put the
   final inout parameters back left-to-right, pop the frame, and deliver `v`;
5. on break/continue escaping the frame, produce a panic (static checking prevents this);
6. on panic/cancel/terminate, do not write back: the taken values are owned by this frame
   and its structural cleanup closes them while the caller is also unwinding.

Call-depth admission occurs after step 2. A frame beyond the fixed 4,000-frame limit runs
no body and follows step 6 with `panic("call depth limit reached")`; cleanup calls themselves
remain admissible so that this unwind cannot be disabled by the limit it is servicing.

Calling a closure first installs its captured values/cells. A primitive call owns every
by-value argument it receives. Values moved into the primitive result or an ordinary
inout writeback leave that owner; every argument remainder enters structural cleanup in
reverse parameter order before the outcome is delivered. The result remains an owned
intermediate until delivery, so a cleanup failure cleans a still-pending linear result
before propagating the failure. An inout primitive also follows steps 1, 4, and 6: a
failure outcome retains every taken value in the call owner and performs no writeback.
Here, failure outcome means an abnormal Core signal (`panic`, cancellation, or termination),
not an ordinary `Result.Err` value returned by a primitive.
Dropping a host representation is never a Core transition. Other primitive behavior
follows `[P-PURE]`, `[P-DRIVER]`, or the concurrency rules. Function entry consumes one
fuel unit and is a cancellation checkpoint.

`[R-CONST]` Forcing an uninitialized constant evaluates dependencies in `K` order and then
its initializer in a scheduler-atomic root frame. The first value is cached. A first
panic is cached and re-raised at every later force. A recursive force is impossible in a
checked program; a recovery program raises the recorded constant-cycle panic.

### 5.3 Normal structural cleanup and unwind

`[R-CLEAN]` Leaving a block/frame normally computes `[S-CLEANUP-PLAN]` for each still-live
owner in reverse ownership-acquisition order. A binding acquires ownership at its
declaration; a context-owner place acquires it when its operand becomes a value. The task
enters `unwind(value(v), plan)`. Each plan entry is an ordinary call and may consume fuel,
cross the driver, spawn inside a nested scope, or suspend. After the plan empties, the
original value continues.

`[R-UNWIND]` An abrupt signal first cancels open child scopes, then builds cleanup plans
for every still-live owner in frames from inner to outer. This includes operands already
produced by a partially evaluated expression, interleaved with bindings newest owner
first.
`cleanup-shield` is incremented while a plan runs, so cancel checkpoints do not replace
the active signal. A cleanup panic or termination is appended to the primary signal's
suppressed list, its own cleanup plan is run, and the remaining original plan continues.
Thus one failing `close` cannot skip a later one. When the last affected frame/scope is
quiescent, the primary signal resumes propagation.

`[R-DROP]` Explicit abandonment (`let _`, wildcard, an unvisited part of a consuming
iterator, or a value displaced by `[R-MAP]`) invokes the same plan and transition, not a
separate destructor path. Its owner is cleared before cleanup begins, so cleanup failure
cannot cause a second cleanup of the same value. Assignment never supplies this transition
for a live linear place; `[S-BIND]` rejects that program.

---

## 6. Concurrent transition relation

### 6.1 Scheduling and checkpoints

`[R-SCHEDULE]` If no task is current, the machine sends the ordered runnable ids and
`event` to `D.choose`. The reply must name a listed id; it becomes current, is removed
from `ready`, and `event` increments. Production FIFO chooses index zero. Seeded/replay
simulation follows `[P-DRIVER]`. A task whose fuel reaches zero is appended to `ready`,
refuelled, and descheduled. Loop back-edges and function entries decrement fuel and check
level-triggered cancellation.

`[R-SPAWN]` In an open lexical scope, `spawn(thunk)` copies the checked capture values,
allocates the least task id, records it in the scope's spawn-order children, appends it to
`ready`, and returns `task(id)` immediately. The child begins by evaluating the thunk;
the operand was not evaluated in the parent.

`[R-JOIN]` Joining a retired successful task returns a semantic copy of its `Data` result.
Otherwise the caller joins the task's waiter list and blocks. Completion wakes joiners in
FIFO order. Joining twice is allowed. A cancelled handle has no guest-observable result;
its owning failed scope propagates first.

### 6.2 Scopes, failure, and cancellation

`[R-SCOPE]` Entering a scope allocates the least scope id and pushes it on its owner's open
scope stack. Ordinary body completion waits for every still-live child without cancelling
it; after every child retires, the body value is delivered and the scope is freed. Abrupt
completion follows `[R-UNWIND]` and cancels live children. A lexical task cannot outlive
either transition.

`[R-CHILD-FAIL]` The first non-cancellation child panic is stored as the scope failure,
siblings and their descendant scopes are marked cancelled, and the owner becomes waiting.
Because the machine takes one task step at a time and cancellation is level-triggered,
later sibling failures arise only from shielded cleanup and are suppressed on the first.
After every child retires, the owner unwinds with the stored failure. A child returning
`Err` is an ordinary value and does not trigger this rule.

`[R-CANCEL]` A cancelled task receives `cancel` at its next suspension or fuel checkpoint.
It begins `[R-UNWIND]`. A checkpoint inside cleanup observes `cleanup-shield > 0` and
continues the cleanup; cancellation is delivered again after the shield falls until the
task retires. Cancellation alone is swallowed by the scope that requested it; its
non-cancellation suppressed cleanup failures are attached to the scope's primary failure.

### 6.3 Channels

`[R-CHANNEL]` `channel(n)` panics for `n < 0`; otherwise it allocates the least channel id
with capacity `n`, open, and empty FIFO structures.

`[R-SEND]` Sending to a closed channel panics. If a receiver waits, the value transfers
atomically to the oldest receiver and both tasks become runnable. Otherwise, when queue
length is below capacity, append the moved value and return `()`. Otherwise enqueue the
sender with ownership of the value and block. At capacity zero only the receiver-handoff
case succeeds.

`[R-RECEIVE]` If the queue is nonempty, remove its front value; if a sender waits, move the
oldest sender's value into the newly free queue slot and wake it. Return `Some(value)`. If
the queue is empty and a rendezvous sender waits, transfer and wake it. If empty and
closed, return `None`. Otherwise enqueue the receiver and block.

`[R-CLOSE-CHANNEL]` Closing marks the channel closed; closing again succeeds. It wakes all
receivers: queued values are assigned FIFO, remaining receivers receive `None`. Waiting
senders are woken to take the closed-channel panic. A cancellation racing a handoff is
resolved by whichever whole machine transition occurs first, so a message is either
fully transferred or remains owned by its sender.

`[R-DEADLOCK]` If `result` is absent, no task is runnable/current, at least one nonretired
task is blocked, and no driver reply is pending, the root receives panic
`every task is blocked: the program cannot make progress`. Its unwind may itself unblock
cleanup work; the machine reports only after that unwind reaches quiescence.

### 6.4 Process termination

`[R-TERMINATE]` The first `terminate(code)` from any task becomes `primary`. Every task is
marked globally cancelled, including the root, except that the initiating task continues
its active unwind. Open scopes cancel and wait; all tasks run shielded structural cleanup.
Later termination requests and cleanup panics are suppressed on `primary`. Only when all
tasks/scopes retire does the machine finish.

`[R-MAIN]` Root `()` or `Ok(())` finishes with code 0. Root `Err(e)` finishes with code 1
and `entry-error = Show(e)` after ordinary root cleanup; it emits no driver stderr or exit
request. A root panic with no termination finishes code 1 and renders the panic. For a
termination primary, code is the requested code except that code 0 becomes 1 when any
nonsuppressed-cancellation cleanup panic is attached; an already nonzero code is
preserved. Suppressed failures are rendered. The driver's `finish` check runs before the
result is returned. The production frontend writes an entry error to host stderr; the
compiler library returns the result as data and never terminates its host process.

---

## 7. Deterministic scopes

`[D-OWNERS]` The static owner of the scope body is its scope site; each lexical spawn site
is another owner. Named helpers retain the caller owner. Concrete callbacks retain their
known owner; a structural callback is unknown. Channel identities are allocation sites or
external parameter identities and flow through locals, captures, parameters, returns,
branches, and loops.

`[D-CONTRACT]` For a successfully checked deterministic scope, consider any two executions
that begin with equal guest values and equal driver worlds but whose `choose` replies are
different legal runnable tasks. If both executions finish without panic, their scope
result and their non-scheduler driver trace are equal. This schedule-independence
proposition is `specified`, not `argued` or `mechanized`. Its static premises are exactly
`[S-SCOPE]`; runtime execution is otherwise the ordinary scope relation.

---

## 8. Stated propositions

Each statement is `specified` by the cited closed rules. None has a paper proof or proof
artifact in this repository.

- **T1 Type soundness.** A closed well-typed Core machine either steps, finishes, or
  produces a defined panic/termination; it does not require an undefined rule.
- **T2 Authority/capture soundness.** Every exercised primitive authority belongs to the
  call-substituted authority projection, unless `U` is true, in which case the answer is
  explicitly unknown rather than an under-approximation.
- **T3 Value semantics.** Replacing semantic copies by COW sharing/reuse does not change a
  Core observation: values contain no guest-observable mutable location.
- **T4 Exclusivity.** A checked transition never reads the internal hole left by an
  inout call or mutating-loop take; `[S-READS]`, `[S-OVERLAP]`, `[S-CALL]`, and
  `[S-FOR-INOUT]` exclude every overlapping access in that window.
- **T5 Data-race freedom.** In this shipped Core (without `Shared`), two tasks never own
  access to the same mutable guest place: spawn copies `Copy` captures and identity-owned
  payloads require `Data`. This proposition is `specified`, not `argued` or `mechanized`.
- **T6 Production preemption.** Under the production FIFO strategy, a continuously
  runnable task is selected after at most one fuel slice per runnable predecessor.
  Simulation strategies need not be fair; they are exploration strategies, not a
  liveness promise.
- **T7 Scope/termination quiescence.** A scope result, propagated failure, cancellation,
  or process result is produced only after every structural child and cleanup plan it
  owns has retired.

The [rule index](core-index.md) ties each proposition and each shipped surface form to
checker/backend fixtures. Tests are conformance evidence, not proofs of these propositions.

---

## 9. Deliberate boundary

- Capability values and attenuation extend values, summaries, and `[P-DRIVER]` when that
  runtime lands; current ambient primitives already exercise nominal authority.
- Information flow is a separate per-value/program-counter relation under ADR-0084. No
  authority result in this Core is presented as flow evidence.
- `Shared`, actors, components, refinements, tagged strings, user trait implementations,
  and effect rows in stored function types are not shipped and have no placeholder rule.
  Their ADR must extend this grammar and index before implementation can claim the gate.
