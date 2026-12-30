# Wizzy Core: argued cases

This page holds the paper arguments that raise a proposition of [Wizzy Core](core.md) from
`specified` to `argued`. In the closed vocabulary of [design/formal.md](../design/formal.md),
`argued` means that a retained proof argument covers the stated premises without a
machine-checked artifact: the argument is mathematics a reader can check line by line, it
is not a test, and it is only as strong as its premises. These arguments cover the
actor-free fragment. Core now specifies actors and actor clauses in T1 to T13, but this page
does not argue those additions or T14.

Each case has the same five parts. The **proposition** is the one `core.md` section 8 states,
quoted, or restated in this page's notation with any sentence the restatement adds marked as
the argument's own. The **premises** are everything the argument rests on beyond the rules
of `core.md`, each with its own evidence class; an `assumed` premise is named as one. The
**argument** is an invariant over machine configurations and its preservation by every
transition that can affect it, case by case, citing rule ids. **What it does not cover**
bounds the claim. The **matrix** names the corpus programs under
`crates/wizc/tests/programs/` (laws 2 to 4 keep theirs in `laws/`) and the Rust tests that
pressure the argument; a `run` program's `main` runs on the bytecode VM and the native tier, and
the corpus runner compares both with the recorded output. A
passing matrix is `tested` evidence about the implementation; it is not part of the proof,
and the proof is not evidence that the implementation follows the rules.

Rule ids such as `[R-CALL]` are the tagged rules of `core.md`. The reader is assumed to know
small-step operational semantics, not this project.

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
authority contained in `proj(S_e)`. (This page adds: a foreign call performs, at the Core level,
the authority of its binding function's row or its component imports' rows, which is contained
the same way.)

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
4. *Confinement.* Let `t` be a task created by `spawn`. Every capability-taking step `t`
   performs, an authority step or not (`net.read`, `net.write` and `net.shutdown_write` carry no
   authority and are covered), other than the `delegate` of a capture, uses a value that `t`
   received as `Delegated<C>` and unwrapped with `receive`, a handle that moved into `t`, or a
   value minted in `t` from those; and a capability reaches `t` only inside `Delegated<C>`, as a
   value, or as the argument of a `delegate` that `t` evaluates. The body of a `supervise` is
   not such a task: it is part of its owner's extent (`[S-SUPERVISE]`), and its steps are its
   owner's.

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
| P3, native reach named | A summary whose evidence set holds `opaque-native` is full-authority-equivalent (`[G-EVIDENCE]`). A restricted launch requires a `native:` grant naming each binding in the verified image's `Reach`, regardless of the binding's class or row | `specified` by `[E-ROOT]` and `[G-EVIDENCE]` ([ADR-0212](../decisions/0212-a-restricted-launch-names-every-native-binding-it-runs.md), [ADR-0237](../decisions/0237-a-launch-is-derived-from-the-verified-image-it-runs.md)). `tested` by `capability_threats.rs` `callbacks_cannot_launder_authority_past_the_launch_filter` and `package_interop.rs` `run_and_test_load_the_locked_libraries_and_the_locked_plugin` |
| P4, trusted contract | A `trusted-native` binding function performs on the host only what its contract's row names, and a component guest reaches the host only through the callables handed to `instantiate` (`[S-BINDING]`, `[S-COMPONENT]`) | `assumed`; the component half rests on wasmtime's isolation, `cited` by ADR-0196 |
| P5, one step at a time | The machine performs one task step per transition (`[R-SCHEDULE]`), so a primitive step is atomic with respect to every other task | `specified` by `[G-MACHINE]` and `[R-SCHEDULE]` |
| P6, a child is outside | A child process runs with the host's authority, not its runner's (`[P-PROCESS]`) | `assumed`; nothing below claims anything about what a child does |
| P7, image reach covers Core | For the launch corollary, the verified image's `Reach` includes the effects of the host operations used by the corresponding Core execution, the subset used ambiently, and each native binding it calls | `assumed`. The correspondence between Core and the verified image is outside this argument |

T2 bounds authority at Core steps using the source summary. The launch corollary uses P7
to relate those steps to admission, and P3 supplies the native admission rule and the
interpretation of T9's native evidence. P4 supplies the host behavior contract for a
granted `trusted-native` binding.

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
restriction never lifting. For a host, rights, admitted ports for each right and private-address
ports shrink, and the chain extends. For a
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
  `now`, `monotonic`, `sleep`, `entropy`, `stdout`, `stderr`, `stdin` for a line or `stdin-read` for
  `read_bytes` and `read_until`, `secret-bytes`), and its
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
of the argument `v`. Then a call through `p` has budget contained in `proj(S_v)`, and its
summary is accounted for by the frame that uses `p`. Forwarding and structured captures
carry that summary within the owner's extent, subject to the scope rules for stranded cleanup.

*Proof.* By `[G-TYPE]`, `forwarded` occurs only at the top of a by-value or `read` parameter
type, and `[S-CLOSURE]` keeps the parameter flow-sensitive while the body only calls it. The
uses of `p` a checked body can make are these.

- A call `p(args)`: `[G-SUMMARY]`'s call rule contributes the symbol `p`, which `σ_φ` replaces by
  `S_v`; the frame entered runs `v`'s body with budget `proj(S_v)`, and `S_v ⊆ σ_φ(S_g)` because
  `σ_φ` substitutes `S_v` for the symbol `p` in `S_g`.
- Passing `p` to a forwarded position of another function `h`: `h`'s frame is entered with
  `σ(q) = σ_φ(p) = S_v`, so the composition of substitutions gives the same bound, by induction
  on the depth of forwarding.
- Capturing `p` in `spawn` or `supervise`: `[S-SPAWN]` requires the `transfer fn` proof
  from `[S-CALL]` for a forwarded spawn capture. A `supervise` body runs inside the owner's
  extent (`[S-SUPERVISE]`). Both rules join the thunk's summary into the owning frame's
  summary, so a call through the captured `p` contributes the same `S_v`. The thunk belongs
  to the owner's scope or supervisor, with retirement and stranded cleanup governed by
  `[R-SCOPE]`.
- Writing `p` into any other position: a field, a payload, a result, a local of function type,
  a non-forwarded parameter or a capture of a closure that escapes. Each is a flow into a
  position whose type is `Fn(...! row(A))` with a settled row, or into a closure whose summary
  holds `p` in `P`. `[S-CLOSURE]` requires a value flowing into a row position to have no
  forwarded position in `P`, and the flow is refused. A capture by a nonescaping closure keeps
  `p` in that closure's `P`, so calling the closure is the first case again.

Hence the substituted argument summary bounds the call through `p` and is included in
the budget that accounts for it. ∎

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
linear value of type `τ` the summaries of its possible closes, including the closes for task
result types. `[G-SUMMARY]` adds the cleanup summaries a callee's `Q` positions select at
each call. By cases on the rule that runs the plan:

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
- A task result closed by `[R-SCOPE]`: the spawning frame acquired the `Task(τ)` handle,
  linear when `τ` is (`[S-TRAITS]`). The static cleanup check of that type includes `τ`'s
  closes, so the spawning frame is `ψ`. The handle's own runtime plan is empty. The scope
  owns the untaken result and runs its plan.
- A task result delivered to a failing joiner under `[R-JOIN]`: `join` forwards cleanup of
  `τ`, so the joiner's frame is `ψ`.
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

**Launch corollary.** Under `[E-ROOT]` and P7, an admitted restricted launch permits the effect
of each host operation the entry can perform and requires unscoped coverage for each ambient
operation. Admission checks the verified image's `Reach`. T2 uses `proj(S_e)` as a static
bound on Core steps. With P3 and P7, each native binding the execution can call has a
`native:` grant and is announced with its class (`unconfined-native`). P4 supplies the
contract for a granted `trusted-native` binding. A granted `opaque-native` binding is
full-authority-equivalent.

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
- *`env.vars(caps)`*: the visible names are the root's `env` bound when one exists, none when
  the root holds neither `env` nor an `env` bound, and the result is restricted unless the root
  holds `env` without a bound. *`env.only(v, names)`*: the
  result sees `names ∩ visible(v)` and is restricted.
- *`time.clock`, `random.source`, `io.console`, `secrets.source`*: the result has no content;
  using it still needs the effect, which the launch corollary covers under P7.
- *`process.runner(caps)`*: bound and restriction are read from the root (`[P-PROCESS]`).
- *`net.host(caps, name)`*: for each right, admitted ports are the union of matching grants.
  An unscoped grant admits every name and port; a scoped grant without a port admits only
  connections. Only matching `private@` grants add private-address ports. A right is kept
  when it admits a port. *`net.host(h, port)`*: the chain is `h`'s; each admitted and
  private-address port set is intersected with `{port}`, and rights whose admitted set becomes
  empty are removed. Either form refuses when no right remains. *`net.connect`, `net.listen`,
  `net.accept`*: the socket or listener keeps the host's or listener's chain (`[P-NET]`).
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
- *Captures of a capability type.* By `[S-SPAWN]`'s capability clause, every occurrence of such a
  capture in `e`, inside closures `e` writes included, is the argument of `delegate`. The capture
  is copied into `t`'s environment bare, but no other code of `t` names it, so the only step of `t`
  that takes it is that `delegate`, whose result `t` can use only after `receive`. This is the
  sense in which it crosses inside `Delegated`: it is present in `t`'s machine state, and it is
  usable there only through the `Delegated<C>` that `t` itself builds. A capture whose type is a
  type parameter without `Transfer` is refused.
- *Captures of a function type.* A capture whose type holds a function type with a row not
  written empty, or a signature that mentions a capability, can cross through a `transfer fn`
  parameter. By `[S-CALL]`, its proof follows immutable aliases and callback captures to
  environment-free functions or closures that copy only `Copy + Transfer` values and already
  proved callbacks. This accounts for every capture without admitting a bare capability.
  The callback's calls contribute their original summary in the owner's extent by Lemma F.
  The other admission for a function of such a type is an immutably bound closure literal
  whose own captures meet no crossing clause, so its environment holds no capability and
  no such function. A capture of a function type whose row is written empty, such as a field
  `work: fn() -> Int`, is held to `[S-CLOSURE]`'s last paragraph
  ([ADR-0211](../decisions/0211-a-function-type-with-no-uses-holds-no-capability.md)). Such a value
  holds no capability: a closure literal is judged where it meets the position, without the
  `delegate` exemption, and a value read from the position was judged when it was placed. Its
  environment therefore holds no capability, and its parameter and result types hold none
  either, by the function clause. So the frames entered through it name no capability of `φ`.
- *Results of `t`'s own steps* are native to `t` when their arguments are.

Now take a capability-taking step of `t`, other than the `delegate` of a capture, using a
capability or handle `v`. The code of the frame that performs it names `v` through a variable
bound in `t` or through the environment of a closure `t` runs, so `v` is a capture of `e`, a
receive or join result, or a result of a step of `t`, or it came from such a closure's
environment. It is not a capture of a capability type, because the only uses of those are
`delegate` arguments. It did not come from the environment of a captured function value, which by
the case above holds none, nor from a closure `t` wrote, whose environment holds values `t`
already had. A receive result holds capabilities only inside `Delegated`, from which `t` reaches
`v` only by `receive`. A handle moved in. A step result is native by induction on the steps of
`t`, the base being the cases just listed. So `v` is native to `t`, for an authority step and for
an authority-free one such as `net.read` or `net.write` on a socket alike, since the induction
never asks whether the step carries authority. The second half of the clause is the capture
cases: the only capability values that enter `t` other than inside `Delegated<C>` are the
`delegate` arguments. ∎

Finding F2 recorded the variant this argument once had to allow, a capability carried in an
empty-row function value; ADR-0211 closed it.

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

For the second part, an ambient primitive reached from `f`'s body puts its id in `amb(S_f)`
(`[G-SUMMARY]`), whether it is reached through a private callee, a cleanup, a constant or
default that holds a function, or a function value `f` creates, stores, returns or passes, since
each of those joins its `amb` whatever provenance the origin takes in `O`. A step attributed to a
call of `f` that runs an ambient primitive runs in a frame whose code is reached from `f`'s body
in one of these ways or through a forwarded argument, whose ambient primitive is the argument's
supplier's, not `f`'s. `[S-AMBIENT]` then refuses `f` unless `ambient ∈ C(f)`. An origin reached through a
public callee of another package is that callee's own obligation, and the callee's `ambient`,
in its `A`, is joined into `S_f` and so into `C(f)` by `[S-USES]`.

The manifest reports `C(f)` and `f`'s evidence set. By `[G-EVIDENCE]`, a call joins the callee's
evidence and no operation removes an entry, so if any attributed step can reach native or
component code, `f`'s evidence holds that class, including through a constant or a default
(`[G-EVIDENCE]`). By P3 the manifest reports an `opaque-native` entry as
full-authority-equivalent. Restricted launch admission uses the image reach as stated in the
launch corollary. ∎

What T9 does not say: it bounds authority through Core steps, not what a `trusted-native` library
does beneath its contract (P4), and it is about public functions of dependency packages; the
root package's functions are bounded by T2 and the launch.

### 1.7 Findings

**F1. A restricted launch runs an opaque-native binding that declares no `uses`.** Under
`--deny-all`, a program whose entry called a `trust opaque-native` binding function with no `uses`
row was admitted and the native code ran with the host's authority, so the launch corollary of T2
and T9's report rested on P3 as an assumption. Closed on 2026-11-16: ADR-0208 refuses the reach,
and ADR-0212 extends the refusal to `trusted-native` bindings and to constants and defaults that
hold a binding's function, so P3 is now `[E-ROOT]`'s rule and the implementation's behaviour.

**F2. An empty-row function value carries a capability into a task.** Spec/11 admitted a spawn
capture of any function value whose type has an empty written row, and the checker followed it:
`crates/wizc/tests/programs/capabilities/an_authority_free_closure_carries_a_capability_it_cannot_use.wzi`
stored `fn() -> Int { pass_on(caps, out) }` in a field typed `work: fn() -> Int`, and the child
narrowed a root it never received through `delegate`. T8's clause 4 held as then stated, but "a
capability crosses into a task only inside `Delegated`" (ADR-0184) was false of values. Closed on
2026-11-16 by [ADR-0211](../decisions/0211-a-function-type-with-no-uses-holds-no-capability.md):
a closure takes a type whose row is written empty only when it captures nothing a crossing clause
refuses, and the program is now `check-fail`.

**F3. `[S-SPAWN]`'s function clause was stated over settled rows.** Core said a function type
"whose row is not `row({})`" makes a capture subject to the closure test. The checker judges the
clause before rows settle, so the row of a closure literal, or of a `let` binding of one even
with an annotation, counts as not empty when it settles empty, and such a capture holding a
capability is refused.
Core admitted it. Corrected in `core.md`, and since ADR-0211 the same predicate, a row written
empty once settled, serves the store site and the spawn site;
`capabilities/an_unannotated_closure_holding_a_capability_does_not_cross.wzi` and
`capabilities/a_function_whose_row_is_unsettled_does_not_cross.wzi` are the fixtures.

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
| T2, launch | a native binding of either class, reached directly, through a constant or through a default, under `--deny-all`, granted, and an unmatched grant | `capability_threats.rs` `callbacks_cannot_launder_authority_past_the_launch_filter` (ADR-0212); `package_interop.rs` `run_and_test_load_the_locked_libraries_and_the_locked_plugin`, through a closure, a generic function and a constant's field to a dependency's binding |
| T2, launch | an ambient path through a constant or a default under a scoped grant | `capability_threats.rs` `a_scoped_grant_refuses_every_ambient_path_to_its_effect` |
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
| T8.2 | a runner's executable bound | corpus `capabilities/a_runner_spawns_only_the_executable_its_grant_names.wzi`, launched under `--allow io, process:./emit` in a world scripting `./emit`: the named executable runs and `./other` is `Denied` naming the bound |
| T8.3 | every alias and stored callback after a revoke, none before | `capability_threats.rs` `revocation_denies_every_alias_and_stored_callback_after_it_and_not_before` |
| T8.3 | a view of a view and a directory opened beneath it | corpus `capabilities/attenuation_only_narrows_and_revocation_reaches_every_derived_value.wzi` |
| T8.3 | a task parked before the revoke acts after it | corpus `capabilities/a_revocation_reaches_a_task_parked_before_it.wzi` |
| T8.3 | a driver operation parked across the revoke | corpus `capabilities/a_read_parked_before_a_revocation_completes_and_the_next_is_denied.wzi`, against a simulated peer that answers 50 ms late: the read submitted before the revoke completes with its bytes, and the next read is `Denied` |
| T8.3 | a socket from a revoked host | `host_net.rs` `a_socket_from_a_revoked_host_refuses_every_later_operation` |
| T8.3 | a revoker in a cancelled task closes once | `capability_threats.rs` `a_revoker_closes_once_when_its_task_is_cancelled` |
| T8.4 | a bare capability, one in a field, one in an `Option`, a closure in a field | corpus `capabilities/a_capability_never_crosses_bare_through_a_task_or_a_channel.wzi`, `core/a_capability_crosses_into_a_task_only_inside_delegated.wzi` |
| T8.4 | a capability as a task result or on a channel | corpus `capabilities/a_capability_is_never_a_task_result_or_a_channel_payload.wzi`; `capability_threats.rs` `capabilities_cannot_cross_a_data_channel` |
| T8.4 | a generic `T` without `Transfer` | corpus `capabilities/a_type_parameter_crosses_only_with_a_transfer_bound.wzi`, `capabilities/a_capability_is_never_a_task_result_or_a_channel_payload.wzi` |
| T8.4 | a closure holding a capability, unannotated | corpus `capabilities/an_unannotated_closure_holding_a_capability_does_not_cross.wzi`; `capability_threats.rs` `a_function_value_that_may_hold_a_capability_cannot_be_spawned` |
| T8.4 | a closure holding a capability meets a type written without `uses`: a field, a named closure stored later, an `Option` payload, a list element, a generic `Box`, a returned closure, a generic capture of `T`, a stored `delegate` | corpus `capabilities/a_function_type_with_no_uses_holds_no_capability.wzi`, `capabilities/an_authority_free_closure_carries_a_capability_it_cannot_use.wzi` (both `check-fail`, finding F2) |
| T8.4 | the neighbours kept: the capability as a parameter, a `uses` row, a held free closure, a console delegated first and handed over | corpus `capabilities/a_function_type_with_no_uses_takes_its_capability_as_a_parameter.wzi` |
| T8.4 | an unsettled row, in an unannotated `Box` or under a local annotation, is refused where it would cross | corpus `capabilities/a_function_whose_row_is_unsettled_does_not_cross.wzi` |
| T8.4 | a parent's capability or function value in a closure nested in the task, a free-closure slot collision; the task's own locals in nested closures admitted | corpus `capabilities/a_nested_closure_carries_no_capability_into_a_task.wzi` (`check-fail`), `capabilities/a_task_closes_over_its_own_locals_in_nested_closures.wzi` |
| T8.4 | delegation, and a recipient after the sender retires | `examples/v0.3/capabilities.wzi`; `capability_threats.rs` `a_read_only_recipient_cannot_write_and_keeps_its_root_after_the_sender_retires`, `delegating_a_capability_is_one_audit_event_and_no_trace_event` |
| T8.4 | a supervised body naming a capability | corpus `core/a_capability_crosses_into_a_task_only_inside_delegated.wzi`; `capability_threats.rs` `a_supervised_body_follows_the_crossing_rule` |
| T8.4 | a runner terminating another runner's child | `host_process.rs` `a_runner_probes_and_terminates_only_children_it_started` |
| T9 | a public function of a path dependency reaching ambient authority | corpus project `fixits/ambient_in_a_dependency/` (`ambient-across-boundary` in the dependency, the fix withheld from the importer); `package_interop.rs` `run_and_test_load_the_locked_libraries_and_the_locked_plugin`, whose `--deny-all` launch is refused for a dependency's `uses ambient` |
| T9 | ambient authority held by a function value a dependency returns | corpus project `fixits/ambient_in_a_returned_closure/` (`speaker()` returns a closure that prints; `ambient-across-boundary` in the dependency, the fix withheld from the importer) |
| T9 | a component or native reach is stopped by the class its evidence names | `package_interop.rs` `each_misbehaving_request_is_stopped_by_the_class_that_owns_it_under_the_twins` |

A corpus program carries its launch grants (`// allow:`) and a simulated world of processes and
a network (`// world:`) into every launch the corpus runner makes, which is how the bounded
runner and the parked read are rows. The oracle runs neither: it has no process or network
primitive, and its root holds no bound.

### 1.9 What this does not cover

- What a child process, a `trusted-native` library or an `opaque-native` library does on the
  host (P2, P4, P6). T8's clauses are about values in Core; a child started with `process` can do
  whatever the host lets it.
- Information flow. T2 and T8 say which authority a program exercises and through which values,
  not what data reaches where (ADR-0084).
- The target driver, which has no reply type in Core (`[P-DRIVER]`).
- Multicore execution: P5 is the single-host-thread runtime's, and T5 under multicore is G-093's.
- Implementation conformance, which the matrix tests and this page does not argue.

## Law 2: value semantics and exclusivity

### Proposition

From [core.md section 8](core.md#8-stated-propositions):

- **T3 Value semantics.** Replacing semantic copies by COW sharing/reuse does not change a
  Core observation: values contain no guest-observable mutable location.
- **T4 Exclusivity.** A checked transition never reads the internal hole left by an
  inout call's take of a place whose type is not `Copy`; `[S-READS]`, `[S-OVERLAP]`, and
  `[S-CALL]` exclude every overlapping access to a place the call takes or copies while its
  window is open.

A Core *observation* is the sequence of labelled transitions a run makes with the outside
world: every `[P-DRIVER]` request with its reply, including each `choose` reply, and the
final `result` of `[R-MAIN]`. COW is copy-on-write: a copy shares storage until one side
writes, and the writer copies first.

### Premises

| Premise | Class |
| --- | --- |
| (V1) The rules of `core.md` sections 1 to 6, applied to a program every `[S-*]` judgment accepts | `specified` |
| (V2) Ownership soundness: in a reachable configuration, a place the ownership map of `[S-JUDGMENT]` calls `live` holds a value and one it calls `moved` holds the hole marker | `argued` as W2 of [T1](#t1-type-soundness) |
| (V3) Cell confinement: a closure holds a cell (a captured `var` it may write) only when it is written directly as the argument for a parameter the callee only calls, by name, in its own synchronous body; any other use of that parameter, including passing it on, makes it escaping, and an escaping closure captures copies. No closure captures a linear value | `specified` by `[S-CLOSURE]`, which states both, and `implemented` in `crates/wizc/src/check/escape.rs` and the linear checker (`resource-captured`) |
| (V4) The memory engines of the bytecode VM and the native tier are instances of the sharing machine defined below | `assumed`; the corpus agreement of the two engines and the matrix are `tested` evidence for it, not proof. Where a release is observable, because the value reaches a channel, the engines release it at the lexical point `[R-CLEAN]` names; elsewhere they release at last use, which no observation sees ([ADR-0209](../decisions/0209-observable-cleanup-is-lexical.md)) |

### Definitions

A *root* is a storage slot that holds a value directly: a local slot of a frame, a cell, a
context-owner place of `[R-CONTEXT]`, a taken `inout` slot of a frame, a caller-owned read
temporary, a channel queue slot, a waiting sender's record, a task's result slot, and the
captures of a prepared child. A place `p = local(x).s_1 ... s_k` (each `s_i` a `field(j)` or
an `index(v)`) names the subtree reached from `x`'s root along the path `s_1 ... s_k`. The
*hole* is the internal marker `[R-LOCAL]` writes for `move(p)` and `[R-CALL]` step 1 writes
for a taken `inout` place, which is always a place whose type is not `Copy`: step 1 copies
every `Copy` place in and leaves it unchanged. `[S-CLEANUP-PLAN]` gives the hole the empty plan ("moved
leaf").

A frame φ *names* a root when its code contains a place expression whose root resolves to
it: a local of φ, or a cell in φ's closure environment. A declared function has no free
locals, so a frame of a declared function names only its own parameters and locals.

**The sharing machine.** Let `H` be a heap of nodes. A node is a scalar, a constructor tag
with a sequence of child references, or a window `(b, lo, hi)` over a sequence node `b` (the
representation `[P-BYTES]` and list slices permit). Every root holds a reference into `H`,
and every node `n` carries a count `rc(n)`. The *unfolding* `[[r]]` of a reference is the
Core value obtained by replacing each reference by the unfolding of its node, a window by
the subsequence `lo .. hi` of its base. The sharing machine runs the rules of `core.md`
with these changes and no others:

- `read(p)` at a `Copy` type returns the reference at `p` and increments its count, instead
  of building a copy (this is the only place `core.md` copies a value, `[R-LOCAL]`); copies
  made by `[R-SPAWN]`, `[R-JOIN]`, `[R-SEND]` of a `Copy` payload, `[S-CLOSURE]` capture and
  `[R-CALL]` step 1's copy of a `Copy` `inout` place are the same operation;
- `move(p)`, and `[R-CALL]` step 1's take of any other `inout` place, move the reference and
  write the hole, in place, into the node that held it;
- a write at a place, which is assignment (`[S-BIND]`), an `inout` write-back (`[R-CALL]`
  step 4), or a primitive's `inout` result (`[P-PURE]`, `[P-BYTES]`), first walks the path
  from the root and, at every node `n` on it with `rc(n) > 1`, replaces the edge into `n`
  by an edge into a fresh shallow copy of `n` (count 1; each child's count incremented) and
  decrements `rc(n)`; a window whose base has count above 1 is replaced the same way by a
  fresh sequence holding its subsequence. It then changes the last node in place;
- a node whose count reaches 0 may be freed, and its storage may be reused for a node
  built later (reuse, as FBIP and Perceus do);
- every primitive is computed on the unfoldings of its arguments.

The relation `R(M, σ)` between a Core configuration `M` and a sharing configuration `σ`
holds when (R1) every root of `σ` holds a reference whose unfolding is the value at the
corresponding root of `M`, a hole for a hole, and cells, task ids, channel ids and the driver
state are identical; (R2) for every node, `rc(n)` is at least the number of edges into
`n` from roots and nodes; and (R3) a node whose count is above 1, and every node reachable from
one, represents a value of a `Copy` type, the type of the position it occupies (`[E-PROGRAM]`
leaves every runtime body a typed instance).

(R3) rests on `[S-TRAITS]`: `Copy` is structural, so a tuple, datatype, collection, option or
result has it only when every part does, a resource never does, and the types that have it
without their parts saying so hold no node of another type (`Fn` holds only `Copy` captures or
cells, which are roots, a `Channel` handle holds an id and not its queue, and a public opaque
non-resource's representation is `Copy`). So every ancestor, along a place, of a node whose type
is not `Copy` has a type that is not `Copy` either.

### Argument for T3

**Lemma 1 (a unique path is private).** In `σ` satisfying (R2), let a write at `p` with
root `ρ` have finished its copying walk, and let `n_0, ..., n_k` be the nodes on the path.
Then no root other than `ρ` reaches any `n_i`.

*Proof.* After the walk, `rc(n_i) = 1` for every `i`: each node either had count 1 or is a
fresh copy with count 1. By (R2) each `n_i` has at most one incoming edge, and it has at
least one, the path edge: from `ρ` for `n_0`, from `n_(i-1)` for `n_i`. Suppose a root
`ρ' ≠ ρ` reaches `n_i` by a path `π`. The last edge of `π` is the only edge into `n_i`, so
`π` passes through `n_(i-1)`, and by induction through `n_0`, whose only incoming edge
comes from `ρ`. A path from `ρ'` cannot pass through the root `ρ`, since roots have no
incoming edges, so `π` does not exist. ∎

**Lemma 2 (copying preserves unfoldings).** The copying walk of a write changes no
unfolding of any root.

*Proof.* Replacing the edge into `n` by an edge into a shallow copy `n'` with the same
children leaves `[[n']] = [[n]]`, so the unfolding of every root through that edge is
unchanged, and every other root still reaches `n` with the same unfolding. The count changes
keep (R2): the copy has exactly one incoming edge and count 1, `n` lost one edge and one
count, and each child gained one edge and one count. A window replaced by a fresh sequence
holding the same octets or elements has the same unfolding. ∎

**Lemma 3 (simulation).** If `R(M, σ)` and `M -> M'` with label `l` (a driver exchange or
none), then `σ -> σ'` with the same label and `R(M', σ')`.

*Proof*, by the transition taken. Every rule of `core.md` sections 5 and 6 other than the
four operations listed above moves references between roots, builds nodes from references
it already holds, or reads unfoldings, and the sharing machine performs the same step on
references; (R1) holds because unfolding commutes with construction and field selection,
and (R2) holds because each edge added comes with a count increment and an edge removed at
most decrements one.

- `read(p)` at a `Copy` type: `M` places a copy `v` of the value at `p`; `σ` places the
  reference `r` at `p`, with `[[r]] = v` by (R1), and increments `rc(r)` for the new edge.
  (R3) is kept, because the node shared is of a `Copy` type and so is everything it reaches.
  The copying walk of a write keeps (R3) too: the fresh copy has count 1, the children whose
  counts it raises lie below a node of count above 1, and after the walk the path is reached
  from no such node (Lemma 1), so the value written there may have any type.
- `move(p)` and the take of an `inout` place: both machines move the value or reference and
  write the hole. The type at `p` is not `Copy` (`[E-PLACE]` and `[R-CALL]` step 1 move only
  such a place), so by (R3) and the remark after it every node on
  the path from the root `ρ` to `p` has count 1 and is reachable from no node of count above 1;
  as in Lemma 1, no root other than `ρ` reaches them, and writing the hole in place changes the
  unfolding at `ρ` alone, as `M'` does. (R3) is kept: the reference moved keeps its count, and
  the hole is no node.
- The copy-in of a `Copy` `inout` place is a `read(p)` at a `Copy` type, the case above.
- A write at `p` of `w`: by Lemma 2 the walk preserves (R1) and (R2). By Lemma 1 the
  in-place change of `n_k` is invisible from every root other than `ρ`, so their unfoldings
  equal those in `M'`, where `[R-LOCAL]`, `[S-BIND]` and `[R-CALL]` change only the value at
  `ρ`. At `ρ` the unfolding after the change is the tree update of `[[ρ]]` at `p` by `[[w]]`,
  which is the value `M'` holds there, including a range write of `[P-BYTES]` whose count of
  octets differs.
- Freeing and reuse: a node with count 0 has no incoming edge by (R2), so no root reaches it
  and no unfolding depends on its storage; reusing it for a new node changes no unfolding.
- A primitive step, including `==`, hashing, ordering, `Show` and every driver request:
  `[P-PURE]`, `[P-BYTES]`, `[P-DRIVER]` and `[P-HOST]` define the step on values, the sharing
  machine computes it on the unfoldings, which are those values by (R1), so result, request
  and reply are equal. No primitive of `core.md` reads a count, an address or whether storage
  is shared: `[P-BYTES]` states that retained storage and copied octets are cost
  observations outside the relation.
- Cells: a closure environment's cell is the same location in both machines and holds a
  reference related by (R1); reading and writing it is a read and a write at the root that
  cell is.
- Scheduling, `[R-SCHEDULE]`: the ready queue, task ids and `choose` are identical by (R1).
  ∎

By Lemma 3 and induction on the length of a run, the sharing machine started from the
related initial configuration makes the same labelled transitions as Core, and so the same
observation, which is the first clause of T3.

**The second clause.** A guest-observable mutable location would be a location two roots
could reach where a write through one root changes what the other reads. In Core the only
locations are roots; a value is a tree (`[G-VALUE]`) and contains no root, except that a
closure's environment may hold a cell. By (V3) a cell-holding closure is never stored in a
field, a collection, a result, a channel or a capture, so no data value holds a cell; the
closure exists only as the value of a parameter the callee calls, and a write through the
cell is a write to the variable the program named, which is the meaning `[S-CLOSURE]` gives
it in both machines. Lemma 1 is the same statement for the sharing machine: after the walk,
the written storage is reached from one root only.

### Argument for T4

Fix a reachable configuration `M` and a task `t`. The *window* of an `inout` call `c` made
by frame ψ in `t` runs from `[R-CALL]` step 1 taking or copying the places `p_1 ... p_k` until
step 4 writes them back or step 6 begins. During it, each `p_i` whose type is not `Copy` holds
the hole and every other `p_i` holds the value it had at step 1, which the callee's copy no
longer shares. A step *reads* a place `q` when it evaluates `read(q)`, `move(q)`, establishes
`loan(q)`, evaluates an index expression or assignment target whose base is `q`, or passes `q`
to a primitive or as a place argument. Reading a copied `p_i` reads no hole, but a write through
an overlapping place would be lost at step 4's write-back, so the claim covers both kinds. `q` and
`p_i` *overlap* when one is a prefix of the other; reading such a `q` reads the hole or a
place inside it.

**Claim.** No step of a checked program reads a place that overlaps a place taken by a call
whose window is open.

*Proof.* Let a step be taken by the top frame φ of some task `t'`.

1. *Other tasks.* If `t' ≠ t`, φ names only roots of `t'`. A task's roots are created in it
   or received by `[R-SPAWN]`, `[R-SEND]`, `[R-RECEIVE]` and `[R-JOIN]`, which copy or move
   values and never a root: a spawn thunk is an escaping closure (`[S-SPAWN]`, (V3)), so it
   holds no cell of its parent, and `[S-TRAITS]` gives `Fn` no `Transfer`, so no closure
   crosses by a channel or a result. A `supervise` body is a task by `[R-SUPERVISE]` and
   captures by `[S-SPAWN]`; under (V3) a parameter it calls is escaping, so it holds no cell
   either. So φ cannot name a root of `t`.
2. *The caller.* ψ itself runs no code while `c` is in its window: its continuation is the
   context `E[call(...)]` of `[R-CONTEXT]`, which resumes only at step 4 or step 6. Under
   step 6 ψ runs `[R-UNWIND]` after the window has closed and after the callee frame φ_c has
   cleaned its own owners (frames retire inner to outer), and it computes plans from values.
   A hole lies only at a place whose type is not `Copy`, and `resource-field` refuses taking
   such a place from beneath a resource (spec/12: a declared resource is one linear leaf), so
   every hole is a structural leaf of tuples, datatypes that are not resources, collections and
   options, whose plans concatenate their children's and give the hole the empty plan. A copied
   place beneath a resource, such as `&h.tag` for a resource `h`, holds its pre-call value, and
   the `Close` of `h` reads that value, not a hole.
3. *Frames above ψ.* Every frame of `t` pushed during the window descends from the callee
   frame φ_c of `c`. φ_c is a frame of a declared function: `[G-TYPE]` gives `Fn` only
   by-value parameters and refuses a declaration with an `inout` parameter as a value
   (`inout-fn-value`), so a call that passes a place resolves to a declaration. So φ_c names its own parameters and locals only, and
   the taken values are its parameters, not ψ's places. A descendant frame names ψ's roots
   only through a cell, and a root of ψ that a cell holds is a `var` that ψ or a frame
   enclosing ψ declared. By (V3) a closure holding that cell was written as a closure
   literal directly in an argument position, lexically inside the variable's scope, and
   reaches the frame that calls it only as the value of a parameter that frame calls and
   never passes on. Follow the chain of such parameters from the descendant back to the
   window: the first link is an argument of a call made at or below φ_c, which is code of φ_c
   or of a descendant and so cannot name ψ's variables, or it is an argument of `c` itself.
   The arguments of `c` are evaluated in ψ before the window opens; a closure literal among
   them is checked by `[S-CALL]` ("its captured places must not overlap them"), with
   `[S-READS]` contributing every place the closure's body, including closures nested in it,
   may access through a capture, assignment targets and place arguments included; a closure-valued argument that is not a literal is a name, a field, an index or
   a call result in ψ, and by (V3) none of those holds a cell, since a parameter passed on is
   escaping and a stored or returned closure captures copies.
4. *Read loans and later arguments.* `[S-CALL]` rejects an `inout` argument that overlaps a
   read loan of the same call, in either written order, so no loan of `c` reads a taken
   place. A loan is formed only for a linear place, and no closure captures a linear value
   (`resource-captured`; spec/12), so no closure argument can write a loaned place while the
   callee reads it. `[S-CALL]` also rejects a later argument that moves an overlapping
   place, and it requires the taken places to be pairwise non-overlapping by `[S-OVERLAP]`,
   so taking `p_j` never reads the hole of `p_i`. The checker treats two places with one
   root as disjoint only when distinct fields separate them before either path selects an
   index, which implies `[S-OVERLAP]`'s condition. Index expressions and value arguments run
   before step 1 (`[G-PLACE]`, `[R-CONTEXT]`), and a place an argument invalidated panics at
   its check before any place is taken.
5. *Primitives.* An `inout` primitive (`[S-PRIMITIVE]`) follows the same steps and calls no
   guest code: no builtin calls back into Wizzy (spec/11, runtime boundary), and the
   callback-taking collection operations are prelude functions in Wizzy, so they are case 3.
6. *Failure inside the window.* A panic, resource limit, cancellation or termination in φ_c
   or a descendant takes step 6: nothing is written back, φ_c's own cleanup closes the taken
   values, and ψ unwinds with each taken place holding the hole and each copied place its
   pre-call value, which is case 2. A failure during ψ's later cleanup cannot reach a hole
   either, because plans hold values (`[S-CLEANUP-PLAN]`) and a hole's plan is empty.

So in every case the step does not read an overlapping place. Because the window is the
only interval in which a call's take leaves a hole in a place a guest can name, and `move`
holes are excluded by the static ownership map under (V2), no checked transition reads a
hole. ∎

### What the argument does not cover

- That the VM and the native tier implement the sharing machine (V4), or that their
  reference counts are exact rather than conservative. A leak keeps (R2) and is a cost; an
  undercount would break Lemma 1 and is exactly what V4 assumes away.
- Release points. The sharing machine releases a root where Core does. An engine that
  releases a value earlier, at its last use, changes no observation only when the value
  reaches no channel (`[R-CHANNEL]`); the engines keep every value that does to its lexical
  point, and that they compute "reaches a channel" soundly is part of V4.
- Multicore. Counts are updated by one host thread today; T5 under migration (G-093) owns
  the atomicity premise.
- Code outside Core: a native binding is lent `Bytes` as a copy for the call and a component
  receives canonical-ABI copies (`[P-NATIVE]`, `[P-COMPONENT]`), so neither can write a
  shared node, but the argument does not verify the foreign code.
- Cost. How much a slice retains and what a separating write copies are outside the relation.
- Premise V2 rests on T1's argument, whose own premises (the honest driver, the inventory's
  families and foreign code returning) it inherits.

### Matrix

Each row is a corpus program in `crates/wizc/tests/programs/laws/`. A `run` row's recorded
stdout, stderr and exit code are compared on the VM and the native tier; a `check-fail` row's
refusals are compared by code and line.

| Row | Program | What Core predicts |
| --- | --- | --- |
| Non-literal index overlap | `an_index_is_never_proved_distinct` (`check-fail`) | `[S-OVERLAP]` refuses two `inout` places in one list under literal, computed and equal indices, a field under two indices, a closure argument reading another element, and a place through a slice beside a place through the list (`exclusivity`) |
| Distinct fields | `distinct_fields_are_separate_places` | two `inout` fields of one value, and a closure argument reading a sibling field, are admitted and write back left to right |
| Nested partial paths | `nested_paths_are_separate_only_at_distinct_fields` (`check-fail`) | a place overlaps every place it is a prefix of; a closure reading the taken place, a prefix of it or the whole value is refused, a sibling field is admitted |
| Copies during a call | `a_closure_kept_during_a_call_may_copy_what_the_call_does_not_hold` | a closure kept during a call copies a binding the call does not hold, and an escaping closure written as an argument copies before the call takes its place; each kept closure reads its own copy. The refused form is `a_closure_kept_during_a_call_copies_the_place_the_call_holds` in `refusals/` |
| Element `inout` while iterating | `iterating_a_list_sees_the_value_it_started_with` | `for` iterates the value the list had when the loop began; `inout` writes and pushes during the loop change the list only |
| Read loan overlapping an `inout` | `a_read_loan_and_an_inout_never_share_a_place` (`check-fail`) | a loan and an `inout` of the same place are refused in either order (`resource-borrow-conflict`); disjoint fields are admitted; a closure that would write a loaned place is refused because it captures a linear value (`resource-captured`) |
| A copied place keeps its value on failure | `a_failed_inout_call_leaves_a_copied_place_as_it_was` | an `Int` field of a resource, of a resource inside a struct and of a resource as a map value, and a `String` field, each passed `inout` to a call that changes it and then panics, reaches its limit or is cancelled: the resource's `close` reads the pre-call value; a call that returns writes the change back |
| Panic inside the window | `a_panic_inside_an_inout_call_writes_nothing_back` | the callee's frame closes its working copy, with the callee's change; the caller closes its other owners newest first and not the taken place |
| Cancellation inside the window | `a_cancellation_inside_an_inout_call_writes_nothing_back` | a task cancelled while it holds `&list[1]` closes element 1 as the callee left it, then elements 2 and 0 from the list, then its other owner, once each |
| Resource limit inside the window | `a_resource_limit_inside_an_inout_call_writes_nothing_back` | a limit reached below an `inout` call closes the callee's copy; an `inout` call refused at the limit closes the value it was given, unchanged by the refused body, exactly once |
| Failing cleanup at return | `a_failing_cleanup_at_return_cancels_the_write_back` | when a callee's local close fails on the normal return, the call takes step 6: no write-back, the callee closes the taken value with its change, the caller closes only its other owner |
| `Bytes` slice write separation | `bytes_slices_never_see_each_others_writes` | a slice keeps its octets after the source is written, a write to a slice leaves the source alone, a range `inout` write-back may change the length, and an endian write to a copy leaves the original |
| Map-value `inout` | `a_map_value_is_a_place_of_its_own` | an `inout` map value updates that entry only and leaves a copy of the map alone; a key an argument removed panics at the check and takes nothing; a failure inside the window closes the callee's copy and the map closes its other value |
| Copies never share a write | `copies_never_share_a_write` | assignment, struct copies, by-value arguments, an escaping closure's capture, nested map values and a channel send each keep the value they had |

## Law 3: transfer and cleanup

### Proposition

The two propositions this case adds to [core.md section 8](core.md#8-stated-propositions):

- **T10 Linear ownership.** In every configuration reachable from a checked program, each
  linear leaf (a value of a resource datatype) that has been built and not yet retired has
  exactly one owner, and a retired one has none. An owner is a live local or context-owner
  place, a frame's taken `inout` value, a caller-owned read temporary, a call's transferred
  argument, an entry of a cleanup plan, a channel queue slot, a waiting sender, a prepared
  child's captures, or a retired task's result no join took; a leaf inside an owned aggregate
  is owned through it. A leaf is retired when a constructor pattern takes it apart, when
  `[R-UNWIND]` cleans the fields of a failing close's live argument, or when a primitive
  `Close[d]` consumes it.
- **T11 Single cleanup.** No linear leaf is retired twice, and when the machine finishes,
  every linear leaf built during the run has been retired exactly once, through normal
  return, panic, resource limit, cancellation, refused admission, termination, a scope's
  results no join took, or a retiring channel's queue. The exception is a leaf owned by a
  task still blocked inside a shielded cleanup plan when `[R-DEADLOCK]` reports, or by a task it
  waits for in a scope that plan opened, or queued
  in a channel only such a task reaches: cancellation cannot reach that task, `[R-SCOPE]`
  leaves it where it is, and the leaf is never retired.

A *linear leaf* is a value `ctor(d, c, v*)` of a resource datatype `d`, a compiler-owned
resource of `[G-PROGRAM]`'s `Close` included. A `Task` handle is linear when its result is,
but it is not a leaf: its cleanup plan is empty (`[S-CLEANUP-PLAN]`) and the result it names
belongs to its task and then its scope.

### Premises

| Premise | Class |
| --- | --- |
| (O1) The rules of `core.md` sections 1 to 6, applied to a program every `[S-*]` judgment accepts | `specified` |
| (O2) Ownership soundness, premise V2 of law 2 | `argued` as W2 of [T1](#t1-type-soundness) |
| (O3) Waiter withdrawal. The step that cancels a task blocked in a send, a receive or a join, or wakes a root blocked in one of those operations under `[R-DEADLOCK]`, makes the task runnable and removes it from the waiter list in the same step. Later handoffs can target it only if it waits again | `implemented` by `abandon_wait` and `leave_wait` in [VM tasks](../../crates/wizvm/src/tasks.rs) and `unlink_wait` in the [VM scheduler](../../crates/wizvm/src/scheduler.rs), `tested` by the matrix, and `specified` by `[R-CANCEL]` |
| (O4) The VM and the native tier implement these rules | `assumed`; the matrix is `tested` evidence for the cases it reaches |

### Ghost identity and owners

Instrument the machine with *tags*: each step that builds a linear leaf (`[R-LOCAL]`
construction, a primitive that yields a resource such as a `[P-NET]` socket or a
`[P-PROCESS]` child, a binding's `handle` result of `[S-BINDING]`) attaches a fresh tag `τ`
to it. Tags change no transition; they only let us count. For a configuration `M` let
`Own(M)` be the multiset of tags occurring in values held at owners: the roots of law 2's
definitions and the entries of running cleanup plans, which together are the owners T10 lists
(a cell holds no linear value, since no closure captures one), counting a leaf inside an aggregate at
the aggregate's root, and let `Ret(M)` be the set of tags retired so far. The invariant is

> **I.** Every tag ever attached occurs in `Own(M)` exactly once if it is not in `Ret(M)`, and
> not at all if it is.

T10 is I. The first half of T11, that no leaf is retired twice, follows from I: retiring `τ`
removes its one occurrence and adds it to `Ret`, and a retirement step needs an occurrence.

**Lemma 4 (no duplication).** No transition places a linear value at a second root while it
remains at the first.

*Proof.* `[S-TRAITS]` gives a resource only `Transfer`, and any aggregate holding one
(`Linear`) no `Copy`. The transitions that copy are `read(p)` at a `Copy` type
(`[S-VALUE]`: a non-`Copy` read is a move), the copied captures of `[S-SPAWN]`,
`[S-SUPERVISE]` and `[S-CLOSURE]` (`Copy` required), `[R-RESTART]`'s fresh copies (its
captures are `Copy`, `restart-needs-copy-captures`), `[R-JOIN]` of a `Copy` result, and a
`Copy` payload of `[R-SEND]`. None applies to a linear value. A `Channel` handle is `Copy`,
but the channel, not the handle, owns the queue (`[R-CHANNEL]`). ∎

**Lemma 5 (no loss).** Every transition that removes a linear value from a root either
places it at another root in the same step or begins its cleanup plan, which takes it as a
value whose owner is cleared first (`[R-DROP]`, `[S-CLEANUP-PLAN]`).

The proof is the case analysis below, which is also the proof that I is preserved.

### Preservation of I, case by case

Construction attaches a fresh tag at one root, the context owner of `[R-CONTEXT]`, and keeps
I. A step that does not touch a linear value keeps I trivially. The remaining steps:

**Sequential evaluation.**

- `move(p)` (`[R-LOCAL]`): the value leaves `p`, which receives the hole, and enters the
  context owner. One occurrence moves.
- A constructor, list, map or tuple becoming a value (`[R-LOCAL]`): "transferring a child
  clears its place before establishing the parent owner" (`[R-CONTEXT]`), so each child's
  occurrence moves into the aggregate.
- Map literal collision (`[R-MAP]`): the displaced value becomes a context-owned explicit
  abandonment and runs its plan before the map is delivered; the map is still an owned
  result, and if that plan fails, the map's plan runs before the failure propagates.
- Pattern matching (`[R-CONTROL]`): bindings receive the parts they bind; parts matched by a
  wildcard are abandoned by `[R-DROP]` in reverse structural order. A guard cannot move a
  linear value (spec/12), so an arm that is not taken has moved nothing.
- Binding and assignment (`[S-BIND]`): an assignment target's linear leaves must all be
  moved, so by (O2) it holds holes and no occurrence is overwritten. A loop iterating a
  linear collection moves each element to the binder (`[S-CONTROL]`); the unvisited
  remainder on `break`, `return` or a failure is abandoned under `[R-DROP]`.
- Retirement: a constructor pattern on a resource in its own module consumes it
  (`[S-CLOSE]` describes the case in `Close[d]`); `τ` leaves `Own` and enters `Ret`, and the
  fields, which carry their own tags, move to the bindings.

**Calls** (`[R-CALL]`).

- Argument evaluation: each by-value argument and each `owned_read` temporary is a root of
  the caller (a context owner or a read temporary) until the call takes it. A failure in a
  later argument retires those owners in reverse acquisition order, which is the plan case
  below. A read loan moves nothing.
- Step 1: taking an `inout` place moves its value to the call and leaves the hole. If a place
  check panics, no place has been taken, and the evaluated arguments enter structural
  cleanup.
- Step 2 and admission: the frame receives the by-value arguments and taken values. If
  admission is refused, no body runs and the refused owner "must retain transferred values
  and their ordered cleanup plan", so each occurrence moves from frame to plan.
- Step 4: the frame's remaining local leaves are cleaned (the plan case), then each `inout`
  value moves back into its place, replacing the hole, the frame retires, and the result
  moves to the caller as a pending owned result. If a local's cleanup fails, the normal
  continuation is replaced (`[R-CLEAN]`) and the call takes step 6 instead, so nothing is
  written back.
- Step 6: nothing is written back; the taken values are the frame's own owners and its
  structural cleanup closes them; the caller's places keep the hole, whose plan is empty. The
  caller's read temporaries are retired after the callee's cleanup.
- Primitives own their by-value arguments; a value moved into the result or an `inout`
  write-back leaves that owner, and every remainder is cleaned in reverse parameter order
  before the outcome is delivered, the result staying owned until then.
- An explicit `close(v)` refused at the depth limit has not started, so `v` is cleaned as the
  argument of a refused call: its plan is `[Close[d](v)]`, whose implicit entry is exempt from
  admission.
- `[R-DIRTY]`: a callable entered from foreign code runs as ordinary `[R-CALL]` steps of the
  same task and its failure unwinds its own frames before the entry yields it; no unwind
  crosses the foreign frame, so the foreign call's own owners are the caller's.

**Cleanup plans** (`[S-CLEANUP-PLAN]`, `[R-CLEAN]`, `[R-UNWIND]`, `[R-DROP]`).

A plan is computed for every still-live owner of a frame or scope that is being left, newest
first, and it contains values, not places: taking the plan marks the leaves moved, so the
owners hold holes and each occurrence is now in exactly one plan entry. A plan entry
`Close[d](v)` is a call whose first argument moves `v` into the close's frame as its retiring
argument `x`. By `[S-CLOSE]` every normal path of a checked close takes `x` apart exactly once,
which retires `τ`. If the close fails before that, `[R-UNWIND]` binds `x` to its constructor
and cleans the field plans in reverse field order, never `Close[d]` of `x` again, which retires
`τ` with the fields' own tags still owned once each. If it fails after, the fields are bindings
of the close's frame and are cleaned like any owner. A failure inside a plan entry is appended
to the primary's suppressed list, its own plan runs, and the remaining entries continue, so a
failing close never skips a later one. A primitive `Close[d]` (a `fs.File` or `net.Socket`)
retires `τ` in its one step.

**Tasks** (`[R-SPAWN]`, `[R-SUPERVISE]`, `[R-JOIN]`, `[R-SCOPE]`, `[R-CHILD-FAIL]`,
`[R-CANCEL]`).

- Spawn moves each linear `Transfer` capture out of its place into the prepared child in one
  step. If root admission is refused, the child is never published and its captures follow the
  refused-call cleanup in the spawning task. Otherwise the child's root frame installs them as
  its environment (`[R-CALL]`, "Calling a closure first installs its captured values"); a child
  cancelled before it starts runs `[R-UNWIND]` over that frame and closes them. `supervise`
  starts its body the same way; a restarted incarnation receives only copies, since its
  captures are `Copy`.
- A task that retires with `value(v)` moves `v` into its result slot. A cancelled task never
  publishes a result: it is marked only while it does not run, or inside a component call
  that then fails, and it takes `cancel` where it resumes or where the cleanup that shields it
  ends, before any return.
- Join of a linear result moves it out of the slot to the joiner and consumes the handle; the
  handle is linear, so no second join exists. A joiner woken into cancellation owns any result
  already delivered to it and closes it as it unwinds; one that never took it leaves it in the
  slot. A join after the scope exited panics and closes nothing, because the slot was emptied
  at scope exit; for a linear result that join is not even reachable, since `[S-SCOPE]` keeps
  the handle from being written outside the scope and the only path it leaves open, a
  callback that stores the handle, needs a closure capturing a linear value, which is
  refused (`resource-captured`).
- Scope exit, on every path: after every child retires, the owner abandons each result no join
  took under `[R-DROP]`, in spawn order, as one plan; on an abrupt exit this happens after the
  body's own owners are cleaned and before the owners older than the scope. Under a deadlock
  the delivered results are still abandoned at that point.
- Child failure and cancellation start `[R-UNWIND]` in the affected tasks, which is the plan
  case; with (O3) a cancelled task blocked in a channel or join operation leaves the waiter list
  in the same step, so no later handoff targets it.

**Channels** (`[R-CHANNEL]`, `[R-SEND]`, `[R-RECEIVE]`, `[R-CLOSE-CHANNEL]`).

Each of the following is one machine step, so no other step observes a value between two
roots.

- Send with a waiting receiver: the sender's argument moves to the oldest receiver, whose
  blocked operation now holds it as a delivered value.
- Send with room: the argument moves to the queue slot.
- Send without room: the sender is enqueued holding the value (a waiting-sender record is a
  root of the sender).
- Receive from a nonempty queue: the front value moves to the receiver, and if a sender waits,
  its value moves into the slot just freed in the same step.
- Receive at a rendezvous: a waiting sender's value moves to the receiver.
- Close: waiting receivers receive queued values in FIFO order, remaining receivers `None`;
  waiting senders are woken to take the closed-channel panic and still own their values, which
  their unwind cleans.
- A send, receive or join that fails or is cancelled while it holds a payload hands it to its
  task's unwind: a sender owns its value unless the send completed, a receiver owns a value
  delivered to it.
- Retirement: a value stops reaching channel `i` only where `[R-CLEAN]`, `[R-UNWIND]` or
  `[R-DROP]` releases its owner, where `[R-CALL]` cleans a primitive's argument remainder or
  retires a frame and the closure it was called through, or where an assignment overwrites it.
  When the last one is released, the releasing task abandons the queued values in FIFO order
  under `[R-DROP]` as the next entries of the plan it is running, or, at an assignment, which
  runs no plan, as a plan of their own right after it. So retirement is itself a plan step, and
  the queue's values move from the queue slots into plan entries in one step, the plan case
  above. On an abrupt exit that plan is the one `[R-UNWIND]` builds, with the frame's
  non-linear bindings in it in the order `[R-CLEAN]` gives them. A queue cannot
  hold a channel handle, because a payload needs `Transfer` and `Channel` has only `Copy`, so
  reachability of `i` is well founded and the step is defined.

**Termination** (`[R-TERMINATE]`). The initiating task continues its active unwind while every
other task is marked globally cancelled. Frame owners take the plan case of shielded structural
cleanup. The machine waits for tasks and scopes to retire, subject to the `[R-SCOPE]` exception
for cleanup stranded when nothing can run.

Each case moves an occurrence between roots, retires it once, or moves it into a plan entry
whose close retires it once, so I holds after every step, and by induction in every reachable
configuration. ∎ (T10, and the first half of T11.)

### Completion

Let the machine finish, so `result` is present (`[R-MAIN]`). By T7's statement in
`[R-SCOPE]`, ordinary completion waits for the root's children and cleanup plans. On a
deadlock, the root unwinds under `[R-DEADLOCK]` or, if there is a termination primary,
`[R-TERMINATE]` suppresses the deadlock on it. In both cases only the shielded cleanup
and the tasks it waits for can remain stranded as allowed by `[R-SCOPE]` (Lemma S of law 4).

Take a tag `τ` outside `Ret`. By I it occurs at exactly one root. Retiring a frame takes a
plan for every live owner (`[R-CLEAN]`, `[R-UNWIND]`), retiring a scope abandons the results no
join took, and retiring a channel abandons its queue. So `τ` belongs to one of the tasks left
by the stranded-cleanup exception, including values in its scopes, or to a queue in a channel
only such tasks still reach. Cancellation withdraws a parked send, receive or join (O3);
checkpoints in a shielded plan defer delivery (`[R-CANCEL]`), and the task can block again in
the plan or wait for children in a scope the plan opened. These are precisely the remaining
owners T11 allows when the machine finishes. ∎

### What the argument does not cover

- A run that does not finish: a task looping forever keeps its owners, and T11 says nothing
  about it.
- The second `interrupt` that ends the host process at once (`[P-HOST]`): the process ends
  outside the relation.
- Resources a component instance owns in its own store (`[P-COMPONENT]`) and native library
  state behind a handle: the argument counts the guest's leaves, and a handle's close calls its
  cleanup symbol once; what the foreign code does with it is outside Core.
- Spawn admission refusal is reachable only at a declared limit of zero, through the exempt
  close of a refused host entry (`[R-SPAWN]`); the argument covers it, and the corpus matrix,
  which runs at the default limit, does not reach it.

### Matrix

Every handoff here is one whole machine transition in Core, so the schedules that matter
are the orders of those transitions between the parties. Each program forces one order with
spawn order, a rendezvous or a gate under the production FIFO strategy the corpus runner
uses. The other orders are explored on the oracle itself: the ignored sweep
`every_schedule_of_a_law_program_keeps_one_owner_and_one_close` in `crates/wizc/tests/corpus/oracle.rs`
runs every schedule of each concurrent program below on `crates/wizcore`, within a stated budget of
256 schedules of 100,000 steps a program (a larger one is named, not explored), counting
the owners at every step (T10) and checking at the end that every leaf retired once (T11). The
deleted interleaving explorer modelled these transitions abstractly; this sweep runs Core's own
rules on the programs themselves. It checks the oracle against the law, not the engines, which
the rows check under FIFO and the PCT sweep under seeded schedules.

| Row | Program | What Core predicts |
| --- | --- | --- |
| Cancel during send | `a_cancelled_sender_closes_the_value_it_still_holds` | a sender blocked on a full channel and then cancelled closes the value it holds; the buffered value stays with the channel and is closed when `main`'s binding of it is released, after `main ends` |
| Cancel during receive, before delivery | `a_cancelled_receiver_leaves_the_channel_before_a_later_send` | a receiver cancelled while waiting leaves the channel (O3), so a later rendezvous send reaches the next receiver and the value is closed once, by it |
| Cancel during receive, after delivery | `a_receiver_cancelled_after_delivery_closes_what_it_was_given` | a receiver handed a value and cancelled before it runs closes the delivered value as it unwinds |
| Cancel during join | `a_join_interrupted_by_a_failure_closes_the_result_once` | a joiner woken into a scope failure owns the result if it took it, and the scope closes it if not; either way it is closed once |
| Closed channel with a waiting sender | `a_closed_channel_hands_a_waiting_sender_its_value_back` | closing wakes the blocked sender into the closed-channel panic still owning its value, which it closes; the buffered value drains to a later receive |
| Rendezvous | `a_rendezvous_hands_over_only_to_a_waiting_receiver` | at capacity zero a send completes only into a waiting receiver, in either arrival order; an unmatched sender cancelled at a scope failure closes its value |
| Refill from a waiting sender | `a_waiting_sender_refills_the_slot_a_receive_frees` | a receive from a full channel moves the oldest waiting sender's value into the freed slot in the same step; it is closed when `main`'s binding of the channel is released, after `scope left` |
| Dropped channel with buffered resources | `a_dropped_channel_closes_its_buffer_in_the_dropping_task` | the queue closes oldest first, once, in the task whose block releases the last handle, when that block ends: after `fill returns`, not at the last `send` |
| Unjoined results at a failing scope | `a_failing_scope_closes_its_unjoined_results_after_its_body` | the body's owners close first, then the results no join took in spawn order, then the owners older than the scope |
| Deadlock with delivered results | `a_deadlock_cancels_blocked_children_before_closing_results` | the root's deadlock panic cancels the blocked child, which closes what it holds; the delivered result is closed next and the root's own owner last |
| A close blocked at a deadlock | `a_close_blocked_at_a_deadlock_never_finishes` | a task blocked inside a `close` is shielded from cancellation and left where it is; the resource inside the value it was closing is never closed, which is T11's exception |
| A temporary goes with what takes it | `a_temporary_goes_with_what_consumes_it` | an argument or by-value receiver is released at the callee's return, a lent list at the end of the call that read it, a bound scrutinee at the end of its arm, a returned value at the end of its binding's block, an iterated list when its loop ends, a wildcard-matched scrutinee or `let _` at once |
| A lent parameter holds nothing | `a_lent_parameter_holds_nothing` | a channel or a closure lent to a `read` parameter, and a channel lent to an `inout` one, stays with the caller's binding and closes at the end of its block; a channel an `inout` call replaces closes when the new value is put back; by-value parameters, generic ones included, close newest first when their function returns |
| Every exit releases one sequence | `every_exit_releases_one_sequence` | a panic, an inner block's panic, a failing `try`, an early `return`, `continue`, `break` and a sibling's cancellation each release the block's resources, channels, closures and structs holding a channel newest first, interleaved as declared |
| A loop holds its iterable | `a_loop_holds_its_iterable_until_it_ends` | a temporary list of channels or closures closes newest first when its loop ends, after the last turn, at a `break` or on a panic, before the resource declared before the loop; a named list stays with its binding to its block's end |
| An evaluated temporary is the newest owner | `an_evaluated_temporary_is_the_newest_owner_on_unwind` | a channel or closure already evaluated as an argument, a receiver, a list element or a `match` scrutinee closes before the older bindings when a later operand or a guard panics |
| A pattern copies a binding and consumes a temporary | `a_pattern_copies_a_binding_and_consumes_a_temporary` | destructuring a named tuple leaves it with its binding to its block's end; a temporary's part matched by `_` closes at once, a bound part with its binding; a temporary scrutinee's bound part when its arm ends; a named scrutinee and a guarded binding stay with their bindings |
| Observable release is lexical | `observable_cleanup_is_lexical` | a channel's buffer closes where the last binding or parameter holding it is released: after the block in which a callee was its last user, a struct holds it, or a closure of type `fn() -> Int` holds it; at the return of a generic `hold<T>`; at the end of `main` |
| A close that panics or spawns | `a_failing_close_does_not_skip_the_next_one` | among unjoined results and among buffered values, a close that panics does not skip the next close, a close may open a scope and spawn, and the first failure is the primary |
| Refused admission | `a_refused_call_closes_the_argument_it_was_given` | a by-value argument of a call refused at the depth limit is closed once; an explicit `close` refused at the limit is replaced by the exempt implicit close |
| Cancelled before start | `a_child_cancelled_before_it_starts_closes_its_capture` | a child cancelled before its first step closes the capture it took |
| Cancelled through its handle in a send | `a_task_cancelled_in_a_send_closes_the_value_it_still_holds` | `cancel` wakes the blocked sender, which closes the value it still holds and then its own owner |
| Cancelled through its handle before start | `a_task_cancelled_before_it_starts_closes_its_capture_once` | the capture is closed once, by the cancelled child |
| Cancelled through its handle on a timer | `a_task_cancelled_on_a_timer_leaves_its_sleep` | the sleeper leaves its host wait at once and closes what it holds |
| Cancelled while its `close` suspends | `a_cancelled_task_finishes_the_close_it_was_running` | the shielded `close` finishes its receive and prints before the cancellation is delivered |
| Cancelled with children of its own | `a_cancelled_task_waits_for_its_own_children_before_its_older_owners` | the child closes its capture before the cancelled parent closes the owner older than its scope |
| The canceller cancelled | `a_cancelled_owner_still_waits_for_the_task_it_cancelled` | an owner cancelled after its own `cancel` still waits at its scope for that child, which closes first |
| Cancel, then the scope fails | `a_scope_that_fails_after_a_cancel_closes_the_cancelled_task_once` | the cancelled child is no failure; a sibling's panic fails the scope, and every capture is closed once |
| A cancelled task's `close` panics | `a_cancelled_tasks_failing_close_fails_its_scope` | the cleanup failure is a child failure: it cancels the sibling and reaches the supervisor as a `Fault` |
| Termination | `an_exit_closes_every_task_and_buffer` | `exit` cancels every task: a blocked child closes what it holds, the root releases its owners newest first, so the binding declared after the channel closes before the channel's buffer, and the code is the requested one |
| Map literal collision | `a_map_literal_closes_the_value_a_repeated_key_displaces` | the displaced value is closed before the map is delivered, the kept values as the loop consumes them |
| Join after the scope exits | `a_join_after_its_scope_exits_closes_nothing` (`check-fail`) | the path is unreachable: the callback that would keep the handle captures a linear value (`resource-captured`) |
| A `transfer yes` binding handle | `a_binding_handle_crosses_tasks_only_with_transfer_yes` (`check-fail`) | a handle whose clause ends `transfer yes` moves into a task and through a channel; a task-bound handle is refused (`resource-captured`). Its run half is the next row |
| A component's instance and resources | `a_component_instance_or_resource_never_crosses_a_task` (`check-fail`) | an instance, a resource passed to a spawned call and a resource captured by a spawn are each refused (`resource-captured`): they stay on the task that made them, so no handoff exists to be atomic and no run can move one. `component.rs` `a_supervised_trap_is_a_component_trap_fault_and_the_program_goes_on` runs an instance made inside a supervised body, a task, where it is used and ends |
| Delegated capabilities | `a_delegated_capability_moves_through_every_handoff` | a `Delegated<io.Console>` moves through a channel, out of a task as its result and into a task blocked when a sibling fails; each is used only by the side that holds it, and one left in a queue has nothing to close |
| Supervisor failure | `a_supervised_failure_leaves_each_handoff_with_one_owner` | when a supervised domain fails, a value the body received closes once in the body, a task of the body blocked in a send closes its value, a value the body queued stays with the channel and the supervisor's task takes it, and a value queued before the domain closes at its binding's end |
| A native resource moving between tasks | `a_native_handle_moves_between_tasks` (project): a `pub binding`'s `transfer yes` handle, made by its twin under simulation, moves into a task as a spawn argument and through a channel from another module, and each holder reads it | `[R-SEND]` and `[R-SPAWN]` move it as any resource |

## Law 4: supervision and quiescence

### Proposition

The two propositions of [core.md section 8](core.md#8-stated-propositions) this case argues:

- **T7 Scope/termination quiescence.** A scope result, propagated failure, cancellation,
  or process result is produced only after every structural child and cleanup plan it
  owns has retired. The exception is a task blocked inside a shielded cleanup plan once
  nothing can run, with every task it waits for in a scope that plan opened: `[R-SCOPE]` passes
  it, unretired, to the enclosing scope, and the root leaves it where it is, which is T11's
  exception.
- **T12 Fault containment.** Let `supervise(p?, e)` with restart limit `n` run in task `t`.
  (1) Its value is produced only when its domain scope is quiescent as T7 says, and an
  incarnation starts only when the domain holds no task. (2) A value it produces is
  `Err(fault)` exactly when the last incarnation's stored primary is a panic, a resource limit
  or a component trap after `n` restarts, and otherwise `Ok(v)` for the `v` that incarnation
  returned; any other primary, a refused admission of an incarnation's root and a
  cancellation of `t` are raised at `t` and give no value. (3) `[R-DOMAIN-FAIL]` is the only
  transition that turns a failure signal into a guest value. (4) Every incarnation is a fresh
  task whose guest-call count starts at zero and whose captures are copies of those the first
  received; at most `n` restarts happen, and a restart issues no driver request. (5) When
  `Err(fault)` is delivered, every linear leaf an incarnation owned has been retired or is
  owned outside the domain, in a channel queue or by a task the domain did not start, and
  `fault` holds none.

T12 is what [ADR-0130](../decisions/0130-a-bug-kills-a-fault-domain-and-a-supervisor-reports-it.md)
and [ADR-0198](../decisions/0198-a-supervised-body-is-a-task-and-its-fault-is-a-value.md) promise of
`supervise`, stated over Core: the domain dies whole, ordinary code catches nothing, nothing the
domain owned survives except what it handed off, and a restart neither overlaps nor replays.

This page adds one definition. The *delivery* of a scope `s` is the transition that frees `s`:
under `[R-SCOPE]` the body's value continues or the signal that left the scope resumes, and for
a domain `[R-DOMAIN-FAIL]` produces the value. A cancellation is produced at the delivery of the
scope that requested it, which swallows it (`[R-CANCEL]`); the process result is `[R-MAIN]`'s.

### Premises

| Premise | Class |
| --- | --- |
| (Q1) The rules of `core.md` sections 1 to 6, applied to a program every `[S-*]` judgment accepts | `specified` |
| (Q2) T10 and the first half of T11 (law 3); T12(5) alone uses them | `argued` |
| (Q3) One step at a time: a transition is one task step (`[R-SCHEDULE]`), as P5 of law 1 | `specified` |
| (Q4) The VM and the native tier implement these rules | `assumed`; the matrix is `tested` evidence for the rows it reaches |

### Definitions

The *children* of a scope `s` are the tasks `[R-SPAWN]` or `[R-SUPERVISE]` records in `s`, with
any task `[R-SCOPE]` passes to `s`; `D(s)` is the children of `s` and, for each child `c`, `D(s')`
for every scope `s'` that `c` opens. A task is *retired* once its control is `retired(r)`. A task
id `[R-SPAWN]` allocates again names a new task with fresh state, so a retired task stays retired.
A task is *stranded* when it is blocked with `cleanup-shield > 0`, no task is runnable or
current, and no driver reply is pending.

**Lemma Q1 (a task spawns only into its own open scope).** Every task recorded in a scope `s` by
`[R-SPAWN]` or `[R-SUPERVISE]` is started by `s`'s owner while `s` is open.

*Proof.* `[R-SPAWN]` records the child "in an open lexical scope", the innermost scope lexically
enclosing the `spawn` term. `[S-SPAWN]` requires `depth > 0`, and `depth` counts the scopes
lexically enclosing the term in the current function or closure body (`[S-JUDGMENT]`); a closure,
a spawn thunk and a `supervise` body start at depth zero (`[S-SPAWN]` checks the thunk "as if
inside a fresh closure", and `[S-SUPERVISE]` checks its body the same way). So the enclosing
`scope` term is in the same body as the `spawn`, and its frame is below the `spawn` on the same
task's stack: the task that evaluates the `spawn` opened `s` and has not left it. `[R-SUPERVISE]`
and `[R-RESTART]` record only in the domain the owner just opened. ∎

**Lemma Q2 (a task retires with no scope open).** When a task retires, every scope it opened has
been delivered.

*Proof.* A `scope` or `supervise` term pushes its scope when entered, and only its own frame
frees it (`[R-SCOPE]`, and `[R-DOMAIN-FAIL]` through `[R-SCOPE]`). Frames leave a task's stack
innermost first: a value returns through the contexts of `[R-CONTEXT]`, and a signal propagates
frame by frame, `[R-UNWIND]` building plans inner to outer and each scope frame retiring its
scope before the signal passes it ("every other exit retires the scope between its body's owners
and the owners older than it"). A task retires when its root frame leaves, so every scope frame
above the root, and its scope, has gone first. ∎

**Lemma S (only a stranded task is passed).** A task that `[R-SCOPE]` passes to an enclosing
scope, or that the root leaves in its scope, is stranded at that step.

*Proof.* `[R-SCOPE]` passes children only on an abrupt exit, "when nothing can run at all", which
is `[R-DEADLOCK]`'s condition: no task runnable or current and no driver reply pending. The
abrupt exit's `[R-UNWIND]` first cancelled every open child scope, and `[R-CANCEL]` marks each
live child and the children of its scopes. A marked task parked in any wait is removed from it
and appended to `ready` in the same step, and when chosen it receives `cancel` at the operation
unless `cleanup-shield > 0`, when it performs the operation again and may block again. So a
marked task blocked at that step has `cleanup-shield > 0`: it is inside a cleanup plan. A
task passed from an inner scope to `s` was stranded when it was passed and, by the same
condition, still is. ∎

### The argument for T7

**Claim A.** At the delivery of a scope `s`, every task of `D(s)` has retired except stranded
children of `s`, which the delivery passes to the scope whose child `s`'s owner is (at the root,
leaves where they are), and every cleanup plan `s`'s exit runs has finished.

*Proof*, by strong induction on the position of the delivery in the execution.

- *Children.* `[R-SCOPE]` delivers only after every child retires, on both of its exits:
  "Ordinary body completion waits for every still-live child", and every other exit "waits for
  every child to retire". The one departure is the pass, whose tasks are stranded by Lemma S.
  `[R-DOMAIN-FAIL]` inspects the primary only "once every task of the domain has retired", and
  `[R-SUPERVISE]`'s `Ok` leaves under `[R-SCOPE]`.
- *Deeper tasks.* Let `c` be a retired child of `s` and `s'` a scope `c` opened. By Lemma Q2, `s'`
  was delivered before `c` retired, so before `s`. By the induction hypothesis every task of
  `D(s')` had then retired, except stranded children of `s'` passed to the scope whose child `c`
  is, which is `s`: they are children of `s` and the first case covers them. Retired tasks stay
  retired, and by Lemma Q1 no task joins `D(s')` after its delivery, since only `c` records in
  `s'`, and only while `s'` is open.
- *Plans.* The plans `s`'s exit runs are its body's owners on an abrupt exit, cleaned first, and
  the abandonment of the results no join took in spawn order, which `[R-SCOPE]` runs before it
  delivers the body value or lets the signal resume. A retired task ran its plans to the end,
  since a frame leaves only after its plan empties (`[R-CLEAN]`: "the original value continues
  after the plan empties"; `[R-UNWIND]`: the primary resumes "when the last affected frame/scope
  is quiescent"). ∎

T7 follows. A scope result is a delivery. A propagated failure is the stored one, raised
only from a scope "whose children have all retired" (`[R-CHILD-FAIL]`), or an abrupt signal resuming past the scope, both
deliveries. A cancellation is produced at the delivery of the scope that requested it. The
process result is produced after the root's body has finished, so by Lemma Q2 every scope the
root opened was delivered; every other task belongs to `D(s)` for one of them, by Lemma Q1 and
induction on the order tasks were started. Under termination, `[R-TERMINATE]` finishes only when
every task has retired or is stranded, and under a deadlock `[R-DEADLOCK]` reports "only after
that unwind reaches quiescence". The stranded tasks are T7's exception. ∎

### The argument for T12

Let `d` be the domain `supervise(p?, e)` opens in task `t`.

**(1)** The value is produced at `d`'s delivery, so Claim A applies. An incarnation starts at
`[R-SUPERVISE]`, when `d` is new and empty, or at `[R-RESTART]`, which `[R-DOMAIN-FAIL]` applies
only once every task of `d` has retired. By Lemma Q1 no code of an incarnation records a task in
`d`, so every task `d` ever holds is an incarnation or one passed to it, and none is left.

**(2)** By the cases of `[R-DOMAIN-FAIL]` once `d` holds no task. An incarnation is cancelled
only when `t` is or at termination, both below, since `d` has no other child whose failure could
cancel it and `[R-DEADLOCK]` wakes only owners and the root. So with no stored failure the
incarnation returned `v`, and `[R-SUPERVISE]` gives `Ok(v)`. A stored panic, resource limit or
component trap (`[R-CHILD-FAIL]` stores exactly these) restarts while the count is below `n`,
and at `n` gives `Err(fault)`. A stored primary of any other kind is raised at `t`. A refused
root admission, for the first incarnation or a restart (`[R-RESTART]` starts it as
`[R-SUPERVISE]` does), is `t`'s own resource-limit failure. A cancellation delivered to `t`
cancels the body and retires `d` under `[R-UNWIND]` with no value, and a termination cancels
`t` with every other task (`[R-TERMINATE]`).

**(3)** A failure signal of `[G-SIGNAL]` becomes a guest value only where a rule makes it one.
`[R-DOMAIN-FAIL]` builds `Fault`. Every other rule that receives a signal propagates it or
stores it, except that `[R-SCOPE]` drops a fault whose owner unwinds before taking it: `[R-CALL]` step 6 and `[R-UNWIND]` propagate after cleanup, `[R-CHILD-FAIL]` stores
the first failure for the owner to raise, `[R-JOIN]` returns only a successful task's result and
gives a cancelled handle no result, `[R-CONST]` caches a panic and raises it again, `[R-DIRTY]`
hands it to the foreign call, which raises it at its own site on return, `[P-COMPONENT]` turns an
entry's failure into a trap that raises at the call, and `[R-MAIN]` renders it into `result`,
which no guest reads. A `Result.Err` a primitive or a function returns is an ordinary value, not
a signal (`[R-CALL]`).

**(4)** `[R-SUPERVISE]` starts each incarnation "under `[R-SPAWN]`", which allocates a task "with
its own count zero", and "the child has a fresh guest-call count". `[R-RESTART]` replaces the
captures by "fresh copies of the ones the first incarnation received", which `[S-SUPERVISE]`
requires to be `Copy` when a policy is written (`restart-needs-copy-captures`); without one,
`n = 0` and no restart happens. The count starts at `0`, `[R-RESTART]` increments it only while
it is below `n`, and neither `[R-SUPERVISE]`, `[R-RESTART]` nor `[R-SPAWN]` issues a driver
request: a restarted body issues only the requests its own new steps make.

**(5)** At `Err`'s delivery every task of `d` has retired and every plan it ran has finished,
by (1) and Claim A. Take a linear leaf an incarnation owned. By T10 it has exactly one owner or
is retired. Its owner is not a frame, a context owner or a waiting-sender record of a task of
`D(d)`, since a retired task has no frames and leaves every waiter list (`[R-CANCEL]`; law 3's
O3); not a task result slot of `D(d)`, since a failed incarnation publishes no result and every
inner scope's delivery abandoned the results no join took; not a plan entry, since every plan
finished. What remains on T10's list is a channel queue slot and the roots of tasks outside
`D(d)`. `Fault` is `Data`, so `Copy`, so not `Linear` (`[S-TRAITS]`), and holds no leaf. ∎

### What the argument does not cover

- Liveness. A body that never finishes, or a close that blocks forever, leaves `supervise`
  without a value; T6, which is `specified`, bounds only scheduling under FIFO. Core has no
  restart window or backoff.
- A native crash, which ends the process outside the relation (P2 of law 1).
- What a `Fault` renders: that `report` reads as the root's rendering of the same failure is
  spec/07's, and its redaction is `[P-SECRET]`'s; neither is argued here.
- Which enclosing scope receives a stranded task matters to T11's exception, not to T7.
- Multicore execution (Q3), and that the engines follow the rules (Q4).

### Matrix

Each row is a corpus program under `crates/wizc/tests/programs/` (in `laws/` unless a directory is
named) or a Rust test named by file and function.

| Row | Evidence | What Core predicts |
| --- | --- | --- |
| A scope's normal exit waits for a live child | `core/an_unjoined_result_closes_when_its_scope_exits` | the body ends, the child finishes after it, its unjoined result closes, and only then does the code after the scope run |
| A failing scope | `a_failing_scope_closes_its_unjoined_results_after_its_body` | the body's owners close, then the unjoined results in spawn order, then the owners older than the scope |
| A deadlock with a blocked child | `a_deadlock_cancels_blocked_children_before_closing_results` | the blocked child is cancelled and closes what it holds before the scope's delivered result closes |
| A task stranded at a deadlock | `a_close_blocked_at_a_deadlock_never_finishes` | the scope is left with the task blocked inside its close, and the older owner closes after it |
| Termination | `an_exit_closes_every_task_and_buffer` | every task unwinds before the process result, with the requested code |
| Termination with a stranded task | `an_exit_leaves_a_close_blocked_at_a_deadlock_where_it_is` | the close blocked on a channel nobody serves stays blocked, the deadlock panic is suppressed on the termination, and the code is the requested one |
| Quiescence before the outcome, restarts that never overlap | `a_supervised_domain_is_quiescent_before_its_outcome` | each incarnation's blocked child and own owner close before the next incarnation starts and before the fault is delivered; values sent before each failure survive with the receiver and close once |
| A panic and a resource limit contained, a returned resource | `a_supervisor_contains_a_panic_and_a_resource_limit` | the body's resource closes before `Err` arrives with kind `Panic`, then `ResourceLimit`; a resource the body returns is owned by the supervisor |
| One request's bug | `supervise/one_requests_bug_ends_that_request_only` | the failing requests are `Err`, the others `Ok` |
| Restart limit | `supervise/restart_runs_the_body_again_and_gives_up_after_its_limit` | the body runs `n + 1` times and the fault reports `n` restarts |
| Nested supervisors | `supervise/nested_supervisors_report_to_the_outer` | the inner domain gives up, `propagate` raises its primary, and the outer domain contains it with no restart |
| A restart over a moved capture | `refusals/a_restarted_body_captures_no_resource` (`check-fail`) | refused (`restart-needs-copy-captures`) |
| A deadlock is no fault | `core/a_deadlock_is_not_a_fault` | the deadlock panic is raised at the owner, not converted |
| A cancelled supervisor | `a_cancelled_supervisor_converts_nothing`; `supervise.rs` `cancellation_reaches_a_supervised_body_and_is_not_converted` | the body closes what it holds, the supervisor's arms never run, and the sibling's panic is the primary |
| Termination inside a body | `an_exit_inside_a_supervised_body_is_not_a_fault` | the body's and then `main`'s owners close, and the process ends with the requested code |
| No catch outside `supervise` | `supervise.rs` `a_plugin_that_panics_is_contained`, `a_supervised_body_closes_the_resource_it_took` | each program's twin without `supervise` ends with code 1 at the first failure |
| A capability in a supervised body | `capability_threats.rs` `a_supervised_body_follows_the_crossing_rule` | the crossing rule of T8 holds for the body |
| A component trap under `supervise` | `component.rs` `a_supervised_trap_is_a_component_trap_fault_and_the_program_goes_on`, on the VM and on native code | `Err` with kind `ComponentTrap`, and the program goes on to a fresh instance |

## T1: type soundness

### Proposition

From [core.md section 8](core.md#8-stated-propositions):

- **T1 Type soundness.** A closed well-typed Core machine either steps, finishes, or
  produces a defined panic/resource-limit/cancellation/termination; it does not require an
  undefined rule.

This page reads it as follows, and the reading is its own. Let `P` be a program every `[S-*]`
judgment accepts, elaborated by section 4, and `M_0` the configuration `[E-ROOT]` and `[R-CALL]`
make for an entry. For every configuration `M` reachable from `M_0`:

- *Progress.* `M` has a `result`, or a rule of sections 5 and 6 applies to `M`, or the next
  transition is a driver exchange of `[P-DRIVER]` (`choose`, a request the current step issues,
  or `complete`). A failure is such a step: it delivers a signal of `[G-SIGNAL]`.
- *Preservation.* Every transition from a well-formed configuration (W, below) gives a
  well-formed one.

W includes law 2's premise V2, ownership agreement, which law 3 also uses as O2; this case is the
argument both premises cite.

### Premises

| Premise | Class |
| --- | --- |
| (T-1) The rules of `core.md` sections 1 to 6, applied to a program every `[S-*]` judgment accepts | `specified` |
| (T-2) P1 of law 1, the honest driver: every reply has its declared type and `choose` names a listed id. A replay whose recording names another id ends at `[P-DRIVER]`'s divergence, outside the guest | `assumed` |
| (T-3) Each primitive's `delta` is defined, as a value or a panic, on every argument value of its inventory signature (`[P-PURE]`: "closed by the generated inventory and these family definitions") | `specified`; this page checks the families, not each inventory row |
| (T-4) Foreign code returns to its boundary: a native symbol returns, after which `[P-NATIVE]` checks its result against the contract and panics otherwise, and a guest returns or traps (`[P-COMPONENT]`); neither touches Core state but through those returns (P2 of law 1) | `assumed` |

### Definitions

**Value typing** `⊢ v : τ` follows `[G-VALUE]` and `[G-TYPE]` by structure: each scalar form has
its domain's type (`fixed(k, n)` has `Fixed(k)`, `raw(w, bits)` has `Raw(w)`), `bytes` has
`Bytes`, `tuple`, `ctor`, `list`, `map`, `set`, `deque` and `heap` have the type their parts give
under `Delta`'s field types, `closure(f, env, S)` has a function type whose parameter and result
types are `f`'s with `env` typed as its captures and whose row contains the projection of `S`
(`[S-CLOSURE]`), `builtin(b)` has its inventory signature, `task(i)` has `Task(τ)` for the result
type of task `i`'s thunk, and `channel(i)` has `Channel(τ)` for the type channel `i` was allocated
at. No value has type `Never`. The hole has no type.

**Well-formed configuration** W:

- (W1) In every task, the residual term of each frame, with the values its context owners hold,
  is typed by `[S-JUDGMENT]` under the frame's `Gamma`, at the type the frame beneath it expects:
  a callee's result type, a loop body's `Unit`, a thunk's result type at a task's root.
- (W2) Ownership agreement: at the program point of a frame's residual, a place the map `L` of
  `[S-JUDGMENT]` calls `live` holds a value of its type, and one it calls `moved` holds the hole;
  a place an open `inout` window took holds the hole (`[R-CALL]` step 1).
- (W3) Every channel queue slot, waiting sender's record and delivered value holds a value of
  its channel's element type, every result slot a value of its task's result type, and every id
  a value holds names an allocated task, channel or scope.
- (W4) No summary has `U` true: a checked program holds no mark (`[S-MARK]`, `[E-EXPR]`).
- (W5) Every plan entry is `Close[d](v)` with `⊢ v : d`, or the release of a channel handle.

**Lemma T-A (canonical forms).** If `⊢ v : τ`, then `v` has the form of `τ`: `true` or `false`
for `Bool`, `ctor(d, c, v*)` for one of `d`'s constructors `c` at `DataType(d, ...)` (`Option`
and `Result` included), `closure` or `builtin` at `Fn`, `task(i)` at `Task`, `channel(i)` at
`Channel`, and the sequence forms at the collection types.

*Proof.* Each form of value typing gives one type constructor, so the form of `τ` fixes the form
of `v`. ∎

**Lemma T-B (unique decomposition).** A term that is not a value is `E[r]` for exactly one
context `E` of `[R-CONTEXT]`, with statements of a block taken in order and a guard after its
pattern succeeds, and a redex `r` whose subterms in evaluation position are values.

*Proof*, by induction on the term. Every compound form of `[G-TERM]` either evaluates its
children through the contexts `[R-CONTEXT]` lists (constructors, collections, `unary`, `binary`,
`field`, `index`, `range`, `if` and `match` scrutinees, `call` and `primitive` arguments,
`return`, loop iterables and conditions), where "only the next unevaluated argument in written
order selects a context" makes the hole the leftmost child that is not a value; or it is a redex
as it stands (`read`, `move`, `closure`, `block`, `loop`, `spawn`, `scope`, `supervise`, `break`,
`continue`). `mark` is excluded by W4. ∎

### Progress

Take `M` well formed with no `result`.

- *No task is current.* If `ready` is nonempty, `[R-SCHEDULE]` sends `choose`, and T-2 gives a
  listed id. If `ready` is empty and an operation is outstanding, the scheduler calls
  `complete(true)` (`[P-DRIVER]`); when that answers nothing and `signal` answers none, no
  outstanding operation can complete and `[R-DEADLOCK]` applies as below. If neither, and a
  nonretired task is blocked, `[R-DEADLOCK]` applies. If none is blocked either, every task has
  retired; the root's retirement was its last frame leaving, which is `[R-MAIN]`'s step, so
  `result` is present, a contradiction.
- *The current task's fuel is zero.* `[R-SCHEDULE]` deschedules it, except inside a constant's
  root frame or a dirty entry, which continue below.
- *Control `eval(e)`, `e` not a value.* By T-B, `e = E[r]`, and by W1 `r` is typed. By cases on
  `r`, with T-A for the form of each value:
  - `read(p)`, `move(p)`: `[S-VALUE]` requires `p` live, so by W2 it holds a value; an index
    step reads a collection or `Bytes` at an index value, which `[P-PURE]` and `[P-BYTES]`
    define, a panic out of range. `[R-LOCAL]` applies.
  - A constructor, collection, `unary`, `binary`, `field`, `index` or `range` whose operands are
    values: `[R-LOCAL]` and `[R-MAP]`, and T-3 for the operators.
  - `closure(f, captures)`: `[R-LOCAL]` builds the value.
  - `if(v, ...)`: `v` is `true` or `false`, `[R-CONTROL]`. `match(v, arms)`: exhaustiveness is
    a static requirement, "so a checked match always selects an arm" (`[G-PATTERN]`), and a
    guard is a `Bool` term (`[S-CONTROL]`) evaluated after its pattern. `[R-CONTROL]` applies.
  - `block`, `loop`: `[R-CONTROL]`, with the iterable a value of one of `[S-CONTROL]`'s kinds.
    `return`, `break`, `continue` become signals.
  - A statement: `bind` matches its irrefutable pattern (`[S-BIND]`); `assign(p, v)` writes a
    place whose root `[S-BIND]` requires mutable, an index out of range panicking; `assert` is an
    `if`.
  - `call(k, v*; ...; p*)`: by T-A `k` is a declaration, a closure or a builtin, and `[R-CALL]`
    applies: a place check panics, admission is granted or refused with a resource limit, and
    a builtin is a primitive.
  - `primitive(b, ...)`: a pure family by T-3; a driver family issues its one request, whose
    reply T-2 types, or answers `Denied` without one (`[P-CAP]`, `[P-NET]`, `[P-PROCESS]`); a
    parking family submits and blocks; a foreign family by T-4; the channel, task and scope
    primitives by their rules of section 6 (`channel(n)` panics for `n < 0`; a send to a
    closed channel panics; a join after its scope panics).
  - `spawn(thunk)`: `[S-SPAWN]` requires `depth > 0`, so by Lemma Q1 of law 4 an open scope of
    the current task encloses the term; `[R-SPAWN]` admits or refuses.
  - `scope(e)`: `[R-SCOPE]`. `supervise(p?, e)`: `p` is a `Restart` value by `[S-SUPERVISE]`
    and `[R-SUPERVISE]` applies, a negative limit panicking.
  - A constant: `[R-CONST]`; a recursive force is impossible in a checked program.
- *Control `eval(v)` or `deliver(r)`.* The innermost frame decides, for every kind of signal:
  a context frame takes a value into its hole and passes any signal outward (`[R-CONTEXT]`,
  `[R-CONTROL]`); a loop frame takes `break` and `continue`; a call frame takes a value or
  `return` by `[R-CALL]` step 4, a `break` or `continue` by step 5, which panics, and a failure
  by step 6; a scope frame by `[R-SCOPE]`; a running plan by `[R-CLEAN]` and `[R-UNWIND]`; a
  spawned task's root retires it, storing a failure by `[R-CHILD-FAIL]` or a value in its
  result slot; the root's root is `[R-MAIN]`.
- *Control `unwind(r, plan)`.* A nonempty plan's next entry is a `Close[d](v)` call, under the
  exempt admission (`[R-CALL]`), or a channel release (`[R-CHANNEL]`); an empty plan resumes `r`.
- *Control `blocked(reason)`.* The task is not current; the first case applies.

### Preservation

By the transition taken.

- `[R-LOCAL]`, `[R-CONTROL]`, `[R-MAP]`: a redex is replaced by a value or a subterm of the type
  `[S-JUDGMENT]` gave it, so W1 holds by the usual replacement lemma: a context typed with a
  hole of type `τ` stays typed when the hole is filled with a term of type `τ`. Pattern bindings
  have the types `[G-PATTERN]`'s match gives the parts. For W2, the static map changes exactly
  as the store does: `move(p)` writes the hole at the leaves `[S-VALUE]` marks `moved`; a
  `Copy` read changes neither; a `bind` adds live leaves holding values; an assignment writes a
  target whose leaves of a type that is not `Copy` `[S-BIND]` requires moved, or discards
  leaves whose type has an empty plan, and marks it live; a reconstructed partial aggregate is
  live again. Branches join only when their shapes agree and a loop's back-edge requires each
  outer place's entry state (`[S-BIND]`, `[S-CONTROL]`), so whichever branch or iteration ran,
  the store agrees with the one map the program point has.
- `[R-CALL]`: the frame's parameters receive values of their declared types (`[S-CALL]`), and
  W2 holds in the callee because its parameters are live. A taken `inout` place holds the hole
  through the window (W2's last clause) and receives a value of its type at step 4; at step 6
  the caller only unwinds, and a hole's plan is empty (`[S-CLEANUP-PLAN]`). A refused admission
  and a place check deliver signals.
- `[R-CLEAN]`, `[R-UNWIND]`, `[R-DROP]`: plans are computed from values by `[S-CLEANUP-PLAN]`,
  which gives `Close[d](v)` exactly at a value of resource type `d`, so W5 holds; taking a plan
  writes holes at the leaves it took, and the owner leaves the map with its frame. A failing
  close binds its retiring argument to its constructor (`[R-UNWIND]`), whose field plans are
  typed the same way.
- Section 6: `[R-SPAWN]` copies `Copy` captures and moves linear ones, and the parent's place
  becomes `moved` (`[S-SPAWN]`); the handle has type `Task(τ)`. `[R-SEND]`, `[R-RECEIVE]` and
  `[R-CLOSE-CHANNEL]` move values of the element type between the sender, the queue and the
  receiver, and `receive` delivers `Some` of one or `None`. `[R-JOIN]` delivers a value of the
  result type. `[R-SUPERVISE]` and `[R-DOMAIN-FAIL]` deliver `Ok(v)` with `⊢ v : τ` or
  `Err(fault)` at `Result(τ, Fault)`. Every id allocated is fresh and names its new entry (W3).
- A primitive step delivers a value of its signature's result type (T-3) or a reply `[P-HOST]`
  maps to one (T-2, T-4), or a signal.
- Scheduling, blocking, waking, cancellation and termination change which task runs and which
  signal it holds, never a value's type.

By induction on the length of an execution, every reachable configuration is well formed and,
by Progress, has a next step or a `result`. ∎

### What the argument does not cover

- The inventory row by row (T-3): the argument relies on `[P-PURE]`'s statement that each
  family defines its exceptional cases, and checks the families' shapes, not the 450 rows.
- What the host and foreign code do (T-2, T-4), and the target driver, which has no reply type in
  Core (`[P-DRIVER]`).
- Termination: T1 promises a next step, not that a run ends. T6 is `specified`.
- That elaboration is total and that the checker implements the `[S-*]` judgments: section 4
  states the first and the exhaustive match in `crates/wizc/tests/corpus.rs` tests it; the oracle,
  whose `NoRule` monitor stops at any configuration where no rule applies, is `tested` evidence
  for the rest within its coverage.
- Actors and their clauses in the Core relation, and the constructs `core.md` section 9
  places outside the relation.

### Matrix

T1's evidence is the oracle's: `crates/wizcore` applies one rule per step and stops with
`Monitor::NoRule` when none applies, and the corpus runner runs every program that claims a rule
and a third of the rest on it in the commit tier, every `run` program in
`every_covered_program_agrees_with_the_oracle`, and every distinct PCT schedule of the concurrent
programs in `every_concurrent_program_holds_under_pct_schedules`. A program outside the oracle's
coverage is named with the construct that puts it there. The rows that press on the cases above:

| Case | Program |
| --- | --- |
| `break` or `continue` escaping a frame panics | refused statically; no program reaches step 5 |
| A place check panics before any place is taken | `laws/a_map_value_is_a_place_of_its_own` |
| A refused admission is a resource limit | `laws/a_refused_call_closes_the_argument_it_was_given`, `laws/a_supervisor_contains_a_panic_and_a_resource_limit` |
| A root blocked inside its own close at a deadlock | `laws/a_root_blocked_in_its_own_close_takes_the_deadlock_panic`: the root takes the deadlock panic at the receive inside the close, the close fails, and the run finishes with code 1 |
| A stranded task at termination | `laws/an_exit_leaves_a_close_blocked_at_a_deadlock_where_it_is`: the machine finishes with the task blocked |
| A join after its scope exits | refused statically: a handle is linear, so the callback that would keep it captures a linear value (`resource-captured`, `laws/a_join_after_its_scope_exits_closes_nothing`) |

## Law 6: simulation adequacy

### Proposition

From [core.md section 8](core.md#8-stated-propositions):

- **T13 Simulation adequacy.** The production and simulation drivers are two modes of the
  one driver relation of `[P-DRIVER]` over the same machine. (1) A run of a checked program
  from an entry under a limit `L` is determined by its inputs: the driver's replies, `choose`
  included, and what native libraries and component guests return. Two runs given the same
  inputs make the same transitions and the same observation, whichever mode gave them.
  (2) The simulation driver gives only replies of the declared types, which are the replies
  production permits, so a simulated run is a run of this relation, and a proposition that
  holds for every sequence of such replies holds of production and simulated runs alike.
  (3) A replay of a simulated run's recording under the same `L` makes the same transitions,
  or reports the first divergence. The target driver is not a mode of the relation, and T13
  says nothing of it.

What a simulated run says about production, read off T13: the laws argued on this page hold
in both modes, since each quantifies over every reply of the declared types; a simulated run's
observation is the observation of every production run given the same inputs; and a simulated
counterexample to a law is a run of the relation, which a production run reaches exactly when
the host gives those replies. The observation is law 2's: the labelled driver exchanges and
the final `result`.

### Premises

| Premise | Class |
| --- | --- |
| (D1) The rules of `core.md` sections 1 to 6, applied to a program every `[S-*]` judgment accepts | `specified` |
| (D2) T1, so every reachable configuration has a defined next step or a `result` | `argued` (above) |
| (D3) The engines implement the relation in both modes | `assumed`; the matrix is `tested` evidence |

### Argument

**Lemma D (one next configuration).** For a configuration `M` and, when the step asks the
driver, the reply it receives, the next configuration is unique.

*Proof.* By T-B of T1 the redex of the current task is unique, and `[R-LOCAL]` performs "the
unique local reduction". Every other source of choice in the relation is one of these, and each
is fixed by the configuration or by a reply:

- *Identities.* Tasks, channels and scopes take "the least unused natural number"
  (`[G-MACHINE]`); directory, file, host, socket, listener, runner and revoker numbers come from
  per-run counters (`[P-CAP]`, `[P-NET]`, `[P-PROCESS]`).
- *Order of data.* Maps and sets iterate in insertion order and a heap in its canonical order
  (`[G-VALUE]`); hashing and equality are structural; an arithmetic NaN is canonical (`[P-PURE]`).
- *Scheduling.* Fuel is counted per back-edge and admitted entry (`[R-SCHEDULE]`), so when a task
  is descheduled depends on the configuration; which task runs next is the `choose` reply; a
  parked operation's completion is a `complete` reply and a host signal a `signal` reply.
- *Host values.* Time, entropy, secret octets, arguments, the environment, files, pipes,
  sockets and child processes reach the machine only as replies of `[P-DRIVER]`, mapped by
  `[P-HOST]`, which is a function of the reply.
- *Foreign code.* `[P-NATIVE]`'s first step is a request whose reply, `library` or `twin`, picks
  the path; on `library` the symbol's return is an input of T13, which the contract checks then
  read as a function of it. A component call's result, or its trap, is an input the same way.

Whether an operation is outstanding, and so whether `[R-DEADLOCK]` or `complete(true)` comes
next, is machine state: an operation is outstanding from its `submit` until its completion or
`abandon`. ∎

**(1)** Two runs from the same `M_0` given the same inputs agree on their first configuration.
If they agree on the `k`th, then by D2 both take a next step, or both have a `result`, since
whether a `result` is present is part of the configuration; the step asks the driver the same
request, since the request is part of the step; and it receives the same reply, by hypothesis.
By Lemma D the `(k+1)`th configurations agree. So the runs agree on every configuration, every
request and every reply, which is the observation.

**(2)** `[P-DRIVER]` states that each reply the simulation gives, a scripted fault's included,
has the declared type, and production permits every reply of the declared type. So every
simulated run is a run of the relation from the same `M_0`. Each law argued on this page is
stated for every execution, with the driver's replies constrained only by their declared types
(P1 of law 1, T-2 of T1); it therefore holds of simulated runs and production runs alike.

**(3)** `[P-DRIVER]`'s replay answers each request and `choose` from the recording and requires
byte-equal events and the recorded chosen task; the first difference, and finishing before or
after the recording, is a divergence, and a replay configured with a different `L` is refused
before execution. Until a divergence the replay gives the recorded run's inputs, so by (1) it
makes the same transitions. ∎

### What the argument does not cover

- Whether a host can give a reply sequence a simulation scripts, or a simulation can script
  every sequence a host gives. A world, a seed and the scripted faults choose among the replies
  of the declared types; a native `library` reply is never given under simulation, which runs the
  twin, and the twin's agreement with the library is the binding's own claim.
- The target driver (`[P-DRIVER]`): it has no reply type in Core, no trace and no replay.
- Timing. Wall-clock time is a reply, and how long a step takes is no part of the relation.
- That the engines implement the relation in both modes (D3), and what the host does beneath a
  reply (P2 of law 1).

### Matrix

| Row | Evidence | What T13 predicts |
| --- | --- | --- |
| A seed is the whole input of a simulated run | `determinism.rs` `a_seed_is_the_whole_of_a_run` | the same seed gives the same run five times; another seed gives another |
| Replay of a concurrent run | `determinism.rs` `a_recorded_concurrent_run_replays_decisions_and_effects` | the replay reproduces stdout with no divergence |
| Seeded PCT schedules replay exactly, and the oracle given the same inputs observes the same | `corpus/schedules.rs` `a_sample_of_concurrent_programs_holds_under_pct_schedules`, `every_concurrent_program_holds_under_pct_schedules` (ignored) | every PCT run of a concurrent program replays from its recording, and the oracle, given its decisions and the same simulated world, observes its output, stderr, exit and host requests |
| The two drivers on the host fixtures | `host_matrix.rs` `the_cell_decides_what_the_two_drivers_must_show` | a `defined` cell shows the same output under the production and the simulation driver; a `host-reported` cell differs only in the host's report |
| Every host occurrence faulted | `backend_artifact_store.rs` `a_fault_injected_in_a_supervised_request_ends_that_request_only` | each injected fault's run replays to the same facts, and only the faulted request fails |
| A replay under a different `L` | `determinism.rs` `a_recorded_concurrent_run_replays_decisions_and_effects` | refused before execution: `ReplayCallDepth`, with no output and no decision taken |
