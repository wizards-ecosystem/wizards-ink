# Wizzy Core: argued cases

## Law 1: authority and manifest soundness

This section argues three propositions of [Wizzy Core](core.md#8-stated-propositions): T2,
authority soundness; T8, capability safety; and T9, manifest soundness. Each is `argued` under
the premises in [1.2](#12-premises): the argument below is a paper proof over the rules of
`core.md`, with no machine-checked artifact. It is about the relation, not the compiler; that
the bytecode VM and the native tier implement the relation is `tested` by the corpus and the
matrix in [1.8](#18-adversarial-matrix), not argued.

Rule names in brackets, such as `[S-SPAWN]`, are the tagged rules of `core.md`. A reader needs
small-step operational semantics and a type-and-effect system; nothing in this page depends on
the compiler's source.

### 1.1 Propositions

Fix a checked program `P` and an entry `e`: `main`, or one `test` block. Write `S_e` for the
summary `[S-JUDGMENT]` gives `e`'s body, and `proj(S)` for the authority set `A` of a summary
after every forwarded position has been replaced by the summary of the argument bound to it
(`[G-SUMMARY]`). A checked program has no mark, so `U` is false in every summary that runs
(`[S-MARK]`, `[R-CONTEXT]`: marks have no reduction).

A **primitive step** reduces `primitive(b, ...)`. Its **authority** `auth(b)` is the nominal
authority set of `b`'s descriptor in the inventory (`[G-PROGRAM]`); a capability primitive's set
is the effect its operation carries, such as `fs.read` for a directory read. An **authority
step** is a primitive step with `auth(b)` nonempty.

A **capability** is a value of a delegable capability nominal of `[P-CAP]` (`Caps`,
`process.Runner`, `fs.Dir`, `env.Vars`, `time.Clock`, `random.Source`, `secrets.Source`,
`net.Host`, `io.Console`) or of `Revoker`. The **handles** are the resources `fs.File`,
`net.Listener` and `net.Socket`, which carry the chain of the capability they came from. A
capability or handle `v` has a **content** `c(v)`, the part of its value a primitive consults:
the root's effects and bounds, a directory's rights, subtree and chain, the names an `env.Vars`
may see, a host's name, rights, ports and chain, a runner's bound and restriction, and a file's,
listener's or socket's rights and chain. The other capabilities have no content beyond their
nominal.

**T2 (authority soundness).** In every execution of `P` from `e`, every authority step performs
authority contained in `proj(S_e)`. A foreign call performs, at the Core level, the authority of
its binding function's row or its component imports' rows, which is contained the same way.

**T8 (capability safety).** In every execution of `P` from `e`:

1. *Unforgeability.* Every capability or handle in a configuration is the root `[E-ROOT]` made,
   the result of a minting step, or a copy or move of one already present. A minting step is a
   primitive step whose arguments include a capability or handle and whose result holds a new
   one: a narrowing (`fs.read_only`, `fs.read_write`, `env.vars`, `env.only`, `time.clock`,
   `random.source`, `secrets.source`, `io.console`, `process.runner`, `net.host`), `revocable`,
   `delegate`, `receive`, a file open, or `net.connect`, `net.listen` and `net.accept`.
2. *Monotone attenuation.* A minting step whose result `v'` holds a capability or handle minted
   from argument `v` gives `c(v') ⊑ c(v)`, where `⊑` is the order of [1.3](#13-definitions): rights,
   names, ports and subtrees only shrink, and a chain only grows by appending.
3. *Revocation.* After the step that closes a `Revoker` with identity `r`, every
   capability-taking primitive step on a value whose chain holds `r` answers `Err(Denied)` and
   issues no driver request. The check and the request are one step, so no step of any task
   falls between them.
4. *Confinement.* Let `t` be a task created by `spawn`. Every authority step `t` performs on a
   capability or handle uses a value that `t` received as `Delegated<C>` and unwrapped with
   `receive`, a handle that moved into `t`, or a value minted in `t` from those. The body of a
   `supervise` is not such a task: it is part of its owner's extent (`[S-SUPERVISE]`), and its
   authority steps are its owner's.

**T9 (manifest soundness).** Let `f` be a public function of a dependency package, with
ceiling `C(f)` (`[S-USES]`). In every execution of any program that imports `f`, the authority
steps attributed to a call of `f` (defined in [1.6](#16-the-argument-for-t9)) perform authority
contained in `C(f)` joined with the authority of the arguments bound to `f`'s forwarded
positions; and if any of them is reached through an ambient primitive, `ambient` is in `C(f)`
(`[S-AMBIENT]`). The manifest reports `C(f)` with the evidence set of `f` (`[G-EVIDENCE]`), so
it over-approximates what a call can do through Core.

### 1.2 Premises

| Premise | Statement | Class |
| --- | --- | --- |
| P1, honest driver | The driver answers each request with a reply of its declared type, performs a request only when one is issued, and resolves a directory path beneath its handle without following a link out of it, or answers `Escape` or `Unsupported` (`[P-DRIVER]`, `[P-CAP]`) | `assumed` |
| P2, host isolation | The host operating system keeps the Wizzy process's memory its own and gives a child process, a native library and a Wasm runtime no channel into the machine state of Core other than the driver and the foreign-call returns `[P-NATIVE]` and `[P-COMPONENT]` define | `assumed` |
| P3, opaque-native excluded | A summary whose evidence set holds `opaque-native` is full-authority-equivalent (`[G-EVIDENCE]`), and a restricted launch refuses an entry whose summary holds one before the entry runs, whatever its rows say | `assumed` here; it is the behaviour of the fix for finding F1 in [1.7](#17-findings), not of the implementation at this revision |
| P4, trusted contract | A `trusted-native` binding function performs on the host only what its contract's row names, and a component guest reaches the host only through the callables handed to `instantiate` (`[S-BINDING]`, `[S-COMPONENT]`) | `assumed`; the component half rests on wasmtime's isolation, `cited` by ADR-0196 |
| P5, one step at a time | The machine performs one task step per transition (`[R-SCHEDULE]`), so a primitive step is atomic with respect to every other task | `specified` by `[G-MACHINE]` and `[R-SCHEDULE]` |
| P6, a child is outside | A child process runs with the host's authority, not its runner's (`[P-PROCESS]`) | `assumed`; nothing below claims anything about what a child does |

P3 matters to T2 only through what native code does beneath the Core step; T2's own statement
is about Core steps and holds without it. P3 matters to the launch corollary of T2 and to T9's
report: without P3, a restricted launch can admit an entry that calls an `opaque-native`
function, whose native code then acts with the host's authority.

### 1.3 Definitions

**Frames and budgets.** A *frame* is the evaluation of one body: a function's or closure's
body entered by `[R-CALL]`, a task's root thunk entered by `[R-SPAWN]` or `[R-SUPERVISE]`, a
`Close[d]` entered by a cleanup plan, a callable entered by a dirty entry `[R-DIRTY]`, and the
entry's body. A frame `φ` is entered with a substitution `σ_φ` of argument summaries for the
body's forwarded positions. Its **budget** is `B(φ) = proj(σ_φ(S_body(φ)))`. Every frame other
than the entry's has an **absorber** `abs(φ)`, the frame whose static summary accounted for
`φ`'s budget:

- the caller, for a call;
- the spawning or supervising frame, for a task's root thunk;
- the foreign call's frame, for a dirty entry;
- for a `Close[d]` entry, the frame that absorbed the value's cleanup, given by Lemma C below.

**Content order.** For the root, `(E', B') ⊑ (E, B)` when `E' ⊆ E` and every bound of `B'`
narrows one of `B`. For a directory, `(R', T', K') ⊑ (R, T, K)` when `R' ⊆ R`, the subtree `T'`
lies within `T` and `K` is a prefix of `K'`. For `env.Vars`, a visible-name set shrinks or stays,
restriction never lifting. For a host, rights and ports shrink and the chain extends. For a
runner, the bound is the root's and the restriction is the root's. A file's rights are within
its directory's and its chain is its directory's; a socket's or listener's chain is its host's.
The capabilities without content compare equal to themselves.

**Exercise.** `t` *uses* a capability `v` in an authority step when `v` is an argument of the
step. A value is *native to* a spawned task `t` when it was the result of `receive` in `t`, a
handle that moved into `t`, or the result of a minting step in `t` all of whose capability
arguments are native to `t`.

### 1.4 The argument for T2

**Invariant J.** For every reachable configuration and every live frame `φ`:

- (J1) `B(φ) ⊆ B(abs(φ))`, and the entry frame's budget is `proj(S_e)`; hence
  `B(φ) ⊆ proj(S_e)` by induction on the absorber chain, which ends at the entry because
  absorbers are entered before the frames they absorb;
- (J2) the residual term of `φ`, its unevaluated part with every pending context owner of
  `[R-CONTEXT]`, has a summary `S` with `proj(σ_φ(S)) ⊆ B(φ)`.

J holds initially: the only frame is the entry's, its residual term is its body, and `[E-ROOT]`
gives it `σ` empty. The step cases below preserve J and establish T2 at each authority step.

**Lemma R (residuals shrink).** If a step reduces the residual `E[r]` of `φ` to `E[r']` without
entering a frame, then `proj(σ_φ(S(E[r']))) ⊆ proj(σ_φ(S(E[r])))`.

*Proof.* `[S-JUDGMENT]` computes the summary of a compound term as the join of its operands'
summaries, so it suffices that `S(r') ⊆ S(r)` for each local reduction. `[R-LOCAL]` replaces a
term by a value or by a subterm (`if`, `match`, short-circuit forms elaborated by `[E-EXPR]` to
`if` and `match`); a value has the empty summary, and a subterm's summary is part of its
parent's. A `match` arm extends the environment with bindings whose values are already
evaluated. `[R-CONTROL]` turns `loop` into its body followed by the loop again, both of which
the loop's summary contains. `[R-CONST]` evaluates a constant initializer, which by
`[R-CONST]` calls no user function or builtin and has the empty summary. A signal (`return`,
`break`, a panic) removes terms. Each case gives a subset. ∎

**Lemma P (primitive families).** For each primitive family, a step of `primitive(b, v*)` in
frame `φ` performs `auth(b)`, and `auth(b) ⊆ B(φ)`.

*Proof.* `[S-PRIMITIVE]` makes the summary of `primitive(b, ...)` exactly the descriptor's
authority origins and facets, so `auth(b) ⊆ proj(σ_φ(S(residual)))`, and J2 bounds that by
`B(φ)`. What remains is to check, family by family, that the step performs nothing beyond
`auth(b)` at the Core level:

- *Pure primitives* (`[P-PURE]`, `[P-BYTES]`): `auth(b) = ∅` and the step issues no request.
- *Ambient host primitives* (`print`, `fs.read_text(path)` and the other forms that take no
  capability): the step issues the request of its descriptor and no other; `auth(b)` is its
  nominal effect.
- *Filesystem* (`[P-CAP]`): a directory operation issues at most one request, the one its
  operation names, after the rights and chain check; its effect is `fs.read` or `fs.write` as
  the operation needs, which is `auth(b)`. A narrowing from the root carries the effect of the
  rights it asks for. `fs-close` and the release of a directory handle carry none.
- *Environment, clock, random, console, secrets*: each issues its one request (`env(name)`,
  `now`, `monotonic`, `sleep`, `entropy`, `stdout`, `stderr`, `stdin`, `secret-bytes`), and its
  descriptor carries `env`, `time`, `random`, `io` or `secrets`. The narrowings (`env.vars`,
  `env.only`, `time.clock`, `random.source`, `io.console`, `secrets.source`) issue no request and
  carry nothing.
- *Network* (`[P-NET]`): `net.connect` carries `net.connect` and issues `net-connect`;
  `net.listen` and `net.accept` carry `net.listen`. `net.read`, `net.write`, `net.shutdown_write`,
  `net.host` and `net.name` carry nothing: they act only on a socket or host already held, which
  is T8's subject, not T2's.
- *Process* (`[P-PROCESS]`): `spawn`, `read`, `write`, `wait`, `liveness` and `terminate` carry
  `process`; `runner`, `identity` and the pipe takes carry nothing.
- *Termination*: `exit` carries `proc` (`[S-PRIMITIVE]`).
- *Capability bookkeeping*: `delegate`, `receive`, `revocable` and `revoke` carry nothing, and
  only `revoke` issues a request, `revoke(revoker)`, which grants nothing.
- *Tasks and channels* (`[R-SPAWN]`, `[R-SEND]`, `[R-RECEIVE]`, `[R-JOIN]`, `[R-CHANNEL]`):
  `auth(b) = ∅`; their cleanup is Lemma C's.
- *Native* (`[P-NATIVE]`): the wrapper's call carries its contract's row by `[S-BINDING]`, and
  the Core step issues one `native` request. What the library does is P4 and P3.
- *Component* (`[P-COMPONENT]`): `instantiate`, each export and each method carry the union of
  the declared imports' rows (`[S-COMPONENT]`); the guest's own instructions are no Core step
  (P2, P4).

No family performs authority outside its descriptor's set, so the step performs `auth(b) ⊆
B(φ)`. ∎

**Lemma F (forwarded positions).** Let `g` declare a parameter `p` whose type is a function type
with the row `forwarded`, and let `φ` be a frame of `g` entered with `σ_φ(p) = S_v`, the summary
of the argument `v`. Then every frame entered by calling through `p` in `φ` has a budget
contained in `proj(S_v) ⊆ B(φ)`, and no other use of `p` in `φ` makes `p` reachable from a
value that outlives `φ`.

*Proof.* By `[G-TYPE]`, `forwarded` occurs only at the top of a by-value or `read` parameter
type, and `[S-CLOSURE]` keeps the parameter flow-sensitive while the body only calls it. The
uses of `p` a checked body can make are these.

- A call `p(args)`: `[G-SUMMARY]`'s call rule contributes the symbol `p`, which `σ_φ` replaces by
  `S_v`; the frame entered runs `v`'s body with budget `proj(S_v)`, and `S_v ⊆ σ_φ(S_g)` because
  `σ_φ` substitutes `S_v` for the symbol `p` in `S_g`.
- Passing `p` to a forwarded position of another function `h`: `h`'s frame is entered with
  `σ(q) = σ_φ(p) = S_v`, so the composition of substitutions gives the same bound, by induction
  on the depth of forwarding.
- Writing `p` into any other position: a field, a payload, a result, a local of function type,
  a non-forwarded parameter or a capture of a closure that escapes. Each is a flow into a
  position whose type is `Fn(...! row(A))` with a settled row, or into a closure whose summary
  holds `p` in `P`. `[S-CLOSURE]` requires a value flowing into a row position to have no
  forwarded position in `P`, and the flow is refused. A capture by a nonescaping closure keeps
  `p` in that closure's `P`, so calling the closure is the first case again. A capture by `spawn`
  is refused by the function clause of `[S-SPAWN]`, since a forwarded row counts as not written
  empty; a capture by `supervise` joins the summary into the owner's (`[S-SUPERVISE]`), which
  is the first case.

Hence `p` reaches only frames budgeted by `proj(S_v)`, and only while `φ` is live. ∎

**Lemma V (stored function values).** If a value `closure(f, env, S)` occupies a place, field,
payload or argument whose type is `Fn(...! row(A))`, then `proj(S) ⊆ A`.

*Proof.* Values reach such a position only by flowing into it, and `[S-CLOSURE]` admits the flow
only when `U` is false, `P` holds no forwarded position and the projection of `S`, or for a
public function its declared ceiling, is contained in `A`. Rows are ordered by inclusion,
covariantly in results and contravariantly in parameters, and every other constructor is
invariant, so a value read back out of a container, a field or a result has a type whose row
contains the row it was admitted at. Copying a value (`[R-LOCAL]` `read`) or moving it does not
change `S`. ∎

**Lemma C (cleanup is absorbed).** Every `Close[d]` frame entered for a value `w` of type `τ` has
an absorber: a frame `ψ`, entered before `w` reached the owner that cleans it, whose static
summary joined the summary of every `Close` that `cleanup(w, τ)` can invoke. So `B(Close) ⊆ B(ψ)`.

*Proof.* `[S-CLEANUP-PLAN]` joins into the summary of a term that owns, abandons or may unwind a
linear value of type `τ` the summary of every `Close[d']` that `cleanup(-, τ)` can reach, and
`[G-SUMMARY]` adds the cleanup summaries a callee's `Q` positions select at each call. By cases
on the rule that runs the plan:

- `[R-CLEAN]` and `[R-UNWIND]`: the owner is a binding or a context owner of `φ`; the term that
  owns it is part of `φ`'s body, so `ψ = φ`.
- `[R-DROP]`, including the values `[R-MAP]` displaces: the abandonment is a term of `φ`'s body,
  so `ψ = φ`.
- `[R-CALL]`'s refused or failed calls clean argument owners and read temporaries; `[S-CALL]`
  joins their cleanup summary into the call's, so `ψ` is the caller.
- A value moved into a channel and closed by `[R-CHANNEL]` in whichever task retires the
  channel, or handed back to a failing sender or receiver by `[R-CLOSE-CHANNEL]`: `send` and
  `receive` forward cleanup of their payload type (inventory: `forwards cleanup T`), so `ψ` is the
  sender's frame for queued values and the receiver's for delivered ones.
- A task result closed by `[R-SCOPE]` or by a failing joiner under `[R-JOIN]`: the result is
  reachable only through a `Task(τ)` handle, which is linear when `τ` is (`[S-TRAITS]`); the
  frame that last owned the handle absorbed `cleanup(Task(τ))`, which reaches `τ`'s closes, and
  `join` forwards cleanup of `τ`. That frame is `ψ`.
- A capture moved into a child that never runs (cancelled before start, or refused admission
  under `[R-SPAWN]`): the thunk's body owns the capture, and its summary joins the spawning
  frame's (`[S-SPAWN]`), so `ψ` is the spawning frame.
- A primitive close (`Close[d]` a primitive id, `[G-PROGRAM]`) is a primitive step of Lemma P
  absorbed the same way.

In every case `ψ` precedes the close and, by J1 at the time `ψ` was live, `B(ψ) ⊆ proj(S_e)`. ∎

**Lemma D (dirty entries).** A frame entered by `[R-DIRTY]` for callable `g` during a foreign
call in frame `φ` has budget contained in `B(φ)`.

*Proof.* A binding callback is held to its own row where it is handed over, and the wrapper's
summary is the union of its contract's row and its callbacks' rows (`[S-BINDING]`); a component
import callable is held to its import's row at `instantiate`, and every wrapper that runs guest
code carries the union of the import rows (`[S-COMPONENT]`). By Lemma V, `proj(S_g)` is
contained in that row, which the wrapper call in `φ` contributes. ∎

**Preservation.** Take a step of task `t` in frame `φ`.

- A step that enters no frame preserves J2 by Lemma R; if it is a primitive step, Lemma P gives
  T2 for it.
- `[R-CALL]` of a known function `g` with arguments `v*` enters `φ'` with `σ_{φ'}` binding each
  forwarded position to its argument's summary. The call term's summary is
  `σ_{φ'}(S_g)` joined with the arguments' (`[G-SUMMARY]`), part of `φ`'s residual, so J2 for `φ`
  gives `B(φ') ⊆ B(φ)`, which is J1 for `φ'` with `abs(φ') = φ`. The residual of `φ'` is `g`'s
  body, whose summary is `S_g`, so J2 holds for `φ'`. Defaults evaluated for omitted arguments
  are part of the call term (`[S-CALL]`).
- A call through a function value `v : Fn(...! row(A))` contributes `A` as supplied authority
  (`[S-CLOSURE]`), and Lemma V gives `B(φ') = proj(S_v) ⊆ A ⊆ B(φ)`.
- A call through a forwarded parameter is Lemma F.
- A requirement call through an interface bound elaborates by `[E-REQUIRE]` to a call of the
  implementation `f` the conformance selects. Its summary at the call site is the requirement's
  ceiling (`[S-ENTAIL]`), and `[S-CONFORM]` holds `f`'s inferred authority within that ceiling,
  so `B(φ') ⊆ B(φ)`.
- `[R-SPAWN]` and `[R-SUPERVISE]` enter the child's root thunk; its summary joins the
  enclosing function's (`[S-SPAWN]`, `[S-SUPERVISE]`), so `abs` is the spawning frame and J1
  holds. `[R-RESTART]` enters the same thunk again under the same bound.
- A cleanup entry is Lemma C; a dirty entry is Lemma D.
- Every other step (scheduling, blocking, waking, delivering a signal, retiring a frame) enters
  no frame and changes no residual except by removing it, so J is preserved.

**Conclusion.** By induction on the length of an execution, J holds in every reachable
configuration, and every authority step performs `auth(b) ⊆ B(φ) ⊆ proj(S_e)`. That is T2. ∎

**Launch corollary.** Under `[E-ROOT]`, a restricted launch admits `e` only when every effect of
`proj(S_e)` is permitted, so every authority step of an admitted execution performs a permitted
effect. With P3, an entry that can reach `opaque-native` code is also refused, so no native code
acts beneath an admitted restricted launch except under a `trusted-native` contract (P4).

### 1.5 The argument for T8

**Clause 1, unforgeability.** By induction on the steps of an execution, every capability or
handle present was made by `[E-ROOT]`, by a minting step, or by copying or moving one present.

- A value is built only by `[R-LOCAL]` from a constructor term, by a primitive step, or by
  `[E-ROOT]`. `[E-PROGRAM]` elaborates constructor terms only from resolved constructors, and
  `[S-VALUE]` refuses construction, constructor patterns and field access of a datatype that is
  opaque outside its module (`sealed-representation`); every capability and handle nominal is
  an opaque declaration of a compiler module that no program writes. So no constructor term in a
  checked program builds one, and no pattern takes one apart.
- `[S-DERIVE]` derives no `Json` conformance for an opaque datatype, and `Json` is entailed for a
  type parameter only through such a conformance (`[S-ENTAIL]`), so decoding (`[E-DERIVE]`)
  builds no capability.
- A foreign boundary returns only the types its signature admits: `[S-BINDING]` admits scalars,
  `read String`, `Bytes` and the binding's own handle resources, and `[S-COMPONENT]` admits
  numbers, `Bool`, `String`, `Bytes`, `List`, `Option`, `Result`, tuples and the component's own
  resources. A capability type in either signature is `unsupported-boundary`. A callback's
  parameters and result are scalars, so a dirty entry returns none.
- The primitives whose results hold a capability or handle are exactly the minting steps of
  clause 1 and `%test_root`, which `[E-ROOT]` alone invokes: a program cannot write a name
  beginning with `%`.
- Every other step copies a value (`read` of a `Copy` place, a capture copied by `[S-SPAWN]`),
  moves one (`move`, a send, a join, `delegate` and `receive` themselves), or does not touch it.

A `process.Identity` is an ordinary record any program can build; it is not a capability, and
clause 3 of `[P-PROCESS]`'s check, not unforgeability, is what makes forging one useless. ∎

**Clause 2, monotone attenuation.** One lemma per minting family; in each, `v` is the capability
argument and `v'` the result.

- *Directory from the root* (`fs.read_only(caps, p)`, `fs.read_write(caps, p)`): the result's
  rights are the asked right plus `read` only when the root holds `fs.read`, and the step answers
  `Denied` unless the root holds the asked effect; its subtree is the root's bound for that effect
  when one exists, and the request opens `p` beneath it (P1); its chain is empty. So
  `c(v') ⊑ c(root)`.
- *Directory from a directory*: the step answers `Denied` unless `v` holds the asked right and
  its chain is unrevoked; `p` is lexically beneath `v`'s directory and is opened beneath `v`'s
  handle (P1); the rights are the asked right plus `read` if `v` holds it, a subset of `v`'s; the
  chain is `v`'s. So `c(v') ⊑ c(v)`.
- *File from a directory* (`open_read`, `open_write`, `open_append`, `create_new`,
  `create_private`): each needs the right it grants, `read` for `open_read` and `write` for the
  rest, and the file keeps `v`'s chain.
- *`env.vars(caps)`*: the visible names are the root's `env` bound when one exists, and the
  result is restricted unless the root holds `env` without a bound. *`env.only(v, names)`*: the
  result sees `names ∩ visible(v)` and is restricted.
- *`time.clock`, `random.source`, `io.console`, `secrets.source`*: the result has no content;
  using it still needs the effect, which T2 bounds by the root.
- *`process.runner(caps)`*: bound and restriction are read from the root (`[P-PROCESS]`).
- *`net.host(caps, name)`*: rights are those the root holds that every scoped grant of the
  right names `name` for, and ports the intersection those grants name. *`net.host(h, port)`*:
  rights and chain are `h`'s, and ports become `{port}` only when `h`'s ports are empty or hold
  `port`. *`net.connect`, `net.listen`, `net.accept`*: the socket or listener keeps the host's or
  listener's chain (`[P-NET]`).
- *`revocable(v)`*, defined only on `fs.Dir` and `net.Host`: the content is `v`'s with one fresh
  revoker identity appended to the chain.
- *`delegate`, `receive`*: the identity on content.

Since `⊑` is transitive and every capability is reached from the root by a finite chain of
minting steps (clause 1), every capability's content is below the root's. ∎

**Clause 3, revocation.** Let `close(revoker)` with identity `r` run at step `n`; by P5 it is one
transition. Clause 1 says a `Revoker` is made only by `revocable`, so no program holds a second
value with identity `r`, and `revoke` is idempotent. Every value whose chain holds `r` was
minted, by clause 2's families, from the view `revocable` returned, since chains only grow by
appending and are copied unchanged by `delegate`, `receive`, file opens and `net` handles. Each
capability-taking primitive on a directory, a file, a host, a listener or a socket checks, in the
step that would submit its request, that no revoker on its chain is closed (`[P-CAP]`,
`[P-NET]`), and on failure answers `Err(Denied)` without a request. So every such step after `n`
is denied. A request submitted before `n`, such as a parked `net.read`, completes or is
abandoned as `[P-DRIVER]` says, and `close` of a file, listener or socket still closes: the
clause speaks of steps after `n`. The capabilities without a chain (`Caps`, `env.Vars`,
`time.Clock`, `random.Source`, `io.Console`, `secrets.Source`, `process.Runner`) are not
revocable, because `revocable` is not defined on them. ∎

**Clause 4, confinement.** Let `t` be spawned by `spawn(e)` in frame `φ`. The values `t` can hold
come from four sources: the captures of `e`, a channel receive, a join, and the results of steps
`t` performs.

- *Channels and joins.* `Channel(τ)` and `Task(τ)` are well formed only when `Transfer(τ)`
  (`[S-TRAITS]`), and no capability, no type that holds one outside `Delegated`, no function type
  and no task-bound handle satisfies `Transfer`; a `Delegated<C>` and the handles `fs.File`,
  `net.Listener`, `net.Socket` do. So a value received or joined holds capabilities only inside
  `Delegated`, and handles that move.
- *Captures.* By `[S-SPAWN]`, a capture whose type holds a capability outside `Delegated` occurs
  in `e` only as the argument of `delegate`, so every use of it in `t` is that `delegate` step,
  whose result `t` can use only after `receive`. A capture whose type is a type parameter without
  `Transfer` is refused. A capture whose type holds a function type with a row not written empty,
  or a signature that mentions a capability, crosses only when it is a closure literal bound once
  immutably whose own captures hold no capability and no such function. What remains is a
  capture of a function type written with an empty row and a signature with no capability, such
  as a field `work: fn() -> Int`. Such a value may carry a capability in its environment. By Lemma V its body's projection is empty, so every
  frame entered through it performs no authority step (T2 applied to that frame: its budget is
  empty), and its result type holds no capability. Through it `t` can run only authority-free
  primitives on the carried capability: a narrowing, `revocable`, `delegate`. What those produce
  leaves the closure only as a result, which holds no capability, or through a channel, which
  carries it inside `Delegated`.
- *Results of `t`'s own steps* are native to `t` when their arguments are.

Now take an authority step of `t` using capability or handle `v`. The step runs in a frame of
`t` with nonempty budget, so the frame is not one entered through an empty-row function value.
The code of that frame names `v` through a variable bound in `t`, so `v` is a capture of `e`, a
receive or join result, or a result of a step of `t`. It is not a bare capture, because the only
uses of those are `delegate` arguments, and a `delegate` step is not an authority step. A receive
result holds capabilities only inside `Delegated`, from which `t` reaches `v` only by `receive`.
A handle moved in. A step result is native by induction on the steps of `t`, the base being the
cases just listed. So `v` is native to `t`. ∎

The clause bounds what `t` can *exercise*. It does not say a capability value never enters
`t`'s machine state bare: a `delegate` argument is copied into `t` before it is wrapped, and an
empty-row function value can carry one in its environment. Finding F2 records the second.

### 1.6 The argument for T9

Let `f` be public in a dependency package and called in frame `φ` of any importing program. Say
a step is *attributed to* the call when it runs in the call's frame `φ_f` or in a frame whose
absorber chain reaches `φ_f` before it reaches `φ`. By J1 every attributed frame has budget
contained in `B(φ_f) = proj(σ_{φ_f}(S_f))`.

`[S-USES]` gives `A_f ⊆ C(f)` with forwarded positions left symbolic, so `proj(σ(S_f)) ⊆ C(f)
∪ ⋃_p proj(σ(p))` over the forwarded positions `p`. Lemma P then bounds every attributed
authority step by that set: T9's first part. A close of a value `f` returns is not attributed to
the call, because Lemma C names the caller, which owns the value, as its absorber; this matches
what a caller pays for when it holds `f`'s result.

For the second part, an ambient primitive reached from `f`'s body contributes an `ambient`
origin to `S_f`'s `O`, including through a private callee, because a call joins the callee's
summary. `[S-AMBIENT]` then refuses `f` unless `ambient ∈ C(f)`. An origin reached through a
public callee of another package is that callee's own obligation, and the callee's `ambient`,
in its `A`, is joined into `S_f` and so into `C(f)` by `[S-USES]`.

The manifest reports `C(f)` and `f`'s evidence set. By `[G-EVIDENCE]`, a call joins the callee's
evidence and no operation removes an entry, so if any attributed step can reach native or
component code, `f`'s evidence holds that class, and with P3 an `opaque-native` entry is reported
full-authority-equivalent. ∎

What T9 does not say: it bounds authority through Core steps, not what a `trusted-native` library
does beneath its contract (P4), and it is about public functions of dependency packages; the
root package's functions are bounded by T2 and the launch.

### 1.7 Findings

**F1. A restricted launch runs an opaque-native binding that declares no `uses`.** Under
`--deny-all`, a program whose entry calls a `trust opaque-native` binding function with no `uses`
row is admitted and the native code runs with the host's authority. The launch corollary of T2
and T9's report need P3, which this implementation does not satisfy. The fix, which refuses such
an entry before `main`, is on another branch; this argument states P3 as that fix's behaviour.
It changes what a program means under a restricted launch and so needs its own record.

**F2. An empty-row function value carries a capability into a task.** Spec/11 admits a spawn
capture of any function value whose type has an empty written row, and the checker follows it.
`crates/wizc/tests/programs/capabilities/an_authority_free_closure_carries_a_capability_it_cannot_use.wzi`
runs on both engines: `main` stores `fn() -> Int { pass_on(caps, out) }` in a field typed
`work: fn() -> Int`, spawns `(job.work)()`, and the child narrows the root it never received
through `delegate` and sends a delegated console back, which a second task uses. The first child
performs no authority step, so T8's clause 4 holds as stated; but "a capability crosses into a
task only as `delegate(...)`" (ADR-0184, spec/11) is false of values. The same closure bound by
`let`, with or without an annotation, is refused
(`an_unannotated_closure_holding_a_capability_does_not_cross.wzi`), because the checker judges
the binding's inferred row. Making the stronger statement
true would refuse programs the spec admits, which needs an ADR; the owner decides whether the
value-level reading is wanted.

**F3. `[S-SPAWN]`'s function clause was stated over settled rows.** Core said a function type
"whose row is not `row({})`" makes a capture subject to the closure test. The checker judges the
clause before rows settle, so the row of a closure literal, or of a `let` binding of one even
with an annotation, counts as not empty when it settles empty, and such a capture holding a
capability is refused.
Core admitted it. Corrected in `core.md`; the unannotated program above is the fixture.

**F4. `[S-AMBIENT]` said a call contributes a callee's ceiling.** The checker adds `ambient` to a
public function's own authority when its ceiling holds `ambient`, and a call joins the callee's
summary, not its ceiling. Corrected in `core.md`, and `[S-USES]`, which T9 needs and Core lacked,
was added.

### 1.8 Adversarial matrix

Each row is one clause and one channel. "Corpus" programs are under
`crates/wizc/tests/programs/` and run on both engines, or are refused by the checker for a
`check-fail` program; the others are Rust tests named by file and function.

| Clause | Channel | Evidence |
| --- | --- | --- |
| T2 | a callback launders authority past the launch | `capability_threats.rs` `callbacks_cannot_launder_authority_past_the_launch_filter` |
| T2 | a closure with authority flows into a field typed without `uses` | corpus `capabilities/a_closure_with_authority_does_not_hide_in_a_field_without_uses.wzi` |
| T2 | a forwarded parameter is stored | corpus `capabilities/a_forwarded_callback_is_not_stored.wzi` |
| T2 | a close that runs in another task is paid for by the sender | corpus `capabilities/a_close_in_another_task_is_paid_for_by_the_sender.wzi` |
| T2 | a narrowed capability still needs its effect | corpus `capabilities/a_narrowed_capability_still_carries_its_effect.wzi` |
| T2, launch | an ambient use under a scoped grant | `capability_threats.rs` `a_scoped_grant_refuses_every_ambient_path_to_its_effect` |
| T2, launch | a target outside the grammar | `capability_threats.rs` `a_target_beyond_the_grammar_is_refused_before_execution` |
| T2, launch | an opaque-native binding under `--deny-all` | none at this revision: finding F1, fixed with its own test on another branch |
| T2 | an export that omits an effect its body needs | `package_interop.rs` `an_effect_the_declaration_omits_is_stopped_by_the_language_check` |
| T2 | the audit agrees with the static manifest | `wzi/tests/cli.rs` `an_audit_records_each_admission_with_its_enforcer_and_matches_the_manifest` |
| T8.1 | constructing or destructuring a sealed nominal | corpus `capabilities/no_program_forges_a_capability.wzi` |
| T8.1 | decoding JSON into a capability or a handle | `capability_threats.rs` `decoding_never_yields_a_capability_or_a_handle` |
| T8.1 | naming an internal builtin such as `%test_root` | `capability_threats.rs` `internal_builtins_cannot_be_named_by_user_code` |
| T8.1 | a component import or a native callback returning a capability | corpus `capabilities/a_foreign_boundary_carries_no_capability.wzi` |
| T8.1 | a forged `process.Identity` | `host_process.rs` `a_runner_probes_and_terminates_only_children_it_started`; corpus `core/a_runner_refuses_an_identity_it_did_not_start.wzi` |
| T8.2 | a reader widened to a writer, an `env.only` asking for more names | corpus `capabilities/attenuation_only_narrows_and_revocation_reaches_every_derived_value.wzi` |
| T8.2 | a scoped grant bounds what the root can narrow | `capability_threats.rs` `a_scoped_grant_bounds_what_the_root_can_narrow` |
| T8.2 | a path that leaves the directory, through `..` or a link | `capability_threats.rs` `a_path_leaving_the_root_is_denied_before_any_forbidden_read`; `host_files.rs` `files_open_read_write_lock_move_and_close_on_the_real_host` |
| T8.2 | a host name that resolves to loopback, a literal endpoint | `host_net.rs` `a_name_that_resolves_to_loopback_is_denied_naming_the_address_and_the_literal_is_admitted`, `a_scoped_grant_admits_the_literal_endpoint_and_refuses_every_other_port_and_name` |
| T8.2 | a runner's executable bound | none: a corpus launch carries no bound, and no host test passes `--allow process:<executable>` |
| T8.3 | every alias and stored callback after a revoke, none before | `capability_threats.rs` `revocation_denies_every_alias_and_stored_callback_after_it_and_not_before` |
| T8.3 | a view of a view and a directory opened beneath it | corpus `capabilities/attenuation_only_narrows_and_revocation_reaches_every_derived_value.wzi` |
| T8.3 | a task parked before the revoke acts after it | corpus `capabilities/a_revocation_reaches_a_task_parked_before_it.wzi` |
| T8.3 | a socket from a revoked host | `host_net.rs` `a_socket_from_a_revoked_host_refuses_every_later_operation` |
| T8.3 | a revoker in a cancelled task closes once | `capability_threats.rs` `a_revoker_closes_once_when_its_task_is_cancelled` |
| T8.4 | a bare capability, one in a field, one in an `Option`, a closure in a field | corpus `capabilities/a_capability_never_crosses_bare_through_a_task_or_a_channel.wzi`, `core/a_capability_crosses_into_a_task_only_inside_delegated.wzi` |
| T8.4 | a capability as a task result or on a channel | corpus `capabilities/a_capability_is_never_a_task_result_or_a_channel_payload.wzi`; `capability_threats.rs` `capabilities_cannot_cross_a_data_channel` |
| T8.4 | a generic `T` without `Transfer` | corpus `capabilities/a_type_parameter_crosses_only_with_a_transfer_bound.wzi`, `capabilities/a_capability_is_never_a_task_result_or_a_channel_payload.wzi` |
| T8.4 | a closure holding a capability, unannotated | corpus `capabilities/an_unannotated_closure_holding_a_capability_does_not_cross.wzi`; `capability_threats.rs` `a_function_value_that_may_hold_a_capability_cannot_be_spawned` |
| T8.4 | a closure in a field typed without `uses`, carrying a capability | corpus `capabilities/an_authority_free_closure_carries_a_capability_it_cannot_use.wzi` (finding F2) |
| T8.4 | delegation, and a recipient after the sender retires | `examples/v0.3/capabilities.wzi`; `capability_threats.rs` `a_read_only_recipient_cannot_write_and_keeps_its_root_after_the_sender_retires`, `delegating_a_capability_is_one_audit_event_and_no_trace_event` |
| T8.4 | a supervised body naming a capability | corpus `core/a_capability_crosses_into_a_task_only_inside_delegated.wzi`; `capability_threats.rs` `a_supervised_body_follows_the_crossing_rule` |
| T8.4 | a runner terminating another runner's child | `host_process.rs` `a_runner_probes_and_terminates_only_children_it_started` |
| T9 | a public function reaching ambient authority across a package | none: no test builds a dependency that does; `[S-AMBIENT]`'s fixture names the gap |
| T9 | a component or native reach is stopped by the class its evidence names | `package_interop.rs` `each_misbehaving_request_is_stopped_by_the_class_that_owns_it_under_the_twins` |

Three rows have no evidence at this revision: F1's, which its fix brings; the runner's
executable bound, which needs a bounded launch; and the cross-package `ambient` row, which needs
a dependency package the tests do not build. None is a gap in the argument; each is a gap in the
evidence that the implementation follows it.

### 1.9 What this does not cover

- What a child process, a `trusted-native` library or an `opaque-native` library does on the
  host (P2, P4, P6). T8's clauses are about values in Core; a child started with `process` can do
  whatever the host lets it.
- Information flow. T2 and T8 say which authority a program exercises and through which values,
  not what data reaches where (ADR-0084).
- The target driver, which has no reply type in Core (`[P-DRIVER]`).
- Multicore execution: P5 is the single-host-thread runtime's, and T5 under multicore is G-093's.
- Implementation conformance, which the matrix tests and this page does not argue.
