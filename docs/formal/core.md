# Wizzy Core

The typed core calculus the surface language elaborates into. This is the definitive
answer to *what does this construct mean* — where the interpreter, the VM and the spec
disagree, this is what they are all trying to be.

Decision: [ADR-0023](../decisions/0023-theory-first.md) §3, sequenced by
[ADR-0042](../decisions/0042-theory-sequencing.md), which makes this document a release
gate for v0.3. Track and theorems: [design/formal.md](../design/formal.md).

**Evidence class of everything below: `specified`.** These are definitions and stated
properties. Nothing here is `argued` and nothing is `mechanized`; where a property is
stated, it is stated as an obligation, not a result.

**Scope.** Core covers what has shipped — values and `let`/`var`, `inout` paths, capture-set
effects, pattern matching, `spawn`/`scope`/channels, and resources. It deliberately omits
generics, traits, modules and the surface's sugar: those elaborate away
([§9](#9-elaboration)). It omits `Shared<T>` and refinements, which have not shipped.

---

## 1. Syntax

### Types

```
κ  ::= io | fs.read | fs.write | net | env | time | random        capability kinds
C  ⊆  finite set of capability kinds                              capture set

τ  ::= Unit | Int | Bool | Str
     | (τ₁, …, τₙ)                                                tuple
     | D[τ̄]                                                       datatype instance
     | List[τ] | Map[τ, τ]
     | (τ̄ ; σ̄) →ᶜ τ                                               function
     | Cap κ                                                      capability value
     | Chan[τ] | Task[τ]
     | Res ρ                                                      resource
```

A function type carries three things: the types of its **by-value** parameters `τ̄`, the
types of its **inout** parameters `σ̄`, and the capture set `C` its body may use. The
surface `uses` clause is a rendering of `C` ([spec/13](../spec/13-effects.md)).

A datatype `D` is declared once, globally, as a set of constructors:
`data D[ᾱ] = c₁(τ̄₁) | … | cₙ(τ̄ₙ)`. A struct is the one-constructor case. `Res ρ` is a
datatype tagged linear.

### Terms and places

```
v  ::= n | b | s | ()                                             literals
     | (v₁, …, vₙ) | c(v̄) | [v̄] | {v̄ ↦ v̄}
     | ⟨λ(x̄; ȳ). e, C⟩                                            closure value
     | cap κ | chan ι | task ι

e  ::= v | x | p
     | (e₁, …, eₙ) | c(ē) | [ē]
     | λ(x̄ : τ̄ ; ȳ : σ̄). e
     | e(ē ; p̄)                                                   call
     | let x = e₁ in e₂                                           immutable binding
     | var x = e₁ in e₂                                           mutable binding
     | p ← e                                                      assignment
     | match e { c₁(x̄₁) ⇒ e₁ ; … }
     | use e                                                      perform a capability
     | spawn e | scope e | send(e, e) | recv(e) | close(e)
     | ⊥                                                          the hole (runtime only)

p  ::= x | p.i | p[e]                                             place
```

**Places are a separate syntactic class and never a value.** There is no term that
produces a `p`, no type of places, and no way to store one. This is the whole of what
"second-class accesses" means (Racordon, *Mutable Value Semantics*), and it is what makes
[§4](#4-exclusivity) a syntactic check rather than an alias analysis.

`⊥` is not source syntax. It marks storage whose value has been moved out for the duration
of a call, and [§5](#5-dynamic-semantics) is what guarantees no rule ever reads it.

---

## 2. Static semantics

Environments carry a **mode** with each binding:

```
m  ::= val | var | lin                                            immutable | mutable | linear
Γ  ::= ∅ | Γ, x :ᵐ τ
```

The judgement is

```
Γ ⊢ e : τ ! C
```

— *under `Γ`, `e` has type `τ` and may use at most the capabilities in `C`*. The `at most`
is deliberate and is what [§8](#8-stated-properties) T2 turns into an obligation.

### Core rules

```
                Γ(x) = τ                          Γ ⊢ p ▷ τ
  (Var)  ─────────────────────────      (Read) ─────────────────────
              Γ ⊢ x : τ ! ∅                     Γ ⊢ p : τ ! ∅


         Γ ⊢ e₁ : τ₁ ! C₁      Γ, x :ᵛᵃˡ τ₁ ⊢ e₂ : τ₂ ! C₂
  (Let)  ────────────────────────────────────────────────────
              Γ ⊢ let x = e₁ in e₂ : τ₂ ! C₁ ∪ C₂


         Γ ⊢ e₁ : τ₁ ! C₁      Γ, x :ᵛᵃʳ τ₁ ⊢ e₂ : τ₂ ! C₂
  (Var-)  ───────────────────────────────────────────────────
              Γ ⊢ var x = e₁ in e₂ : τ₂ ! C₁ ∪ C₂


         Γ ⊢ p ▷ τ    root(p) :ᵛᵃʳ _ ∈ Γ     Γ ⊢ e : τ ! C
  (Asgn) ─────────────────────────────────────────────────────
                    Γ ⊢ p ← e : Unit ! C


         Γ, x̄ :ᵛᵃˡ τ̄, ȳ :ᵛᵃʳ σ̄ ⊢ e : τ ! C′        C′ ⊆ C
  (Lam)  ──────────────────────────────────────────────────────
          Γ ⊢ λ(x̄ : τ̄ ; ȳ : σ̄). e : (τ̄ ; σ̄) →ᶜ τ ! ∅


         Γ ⊢ e : Cap κ ! C
  (Use)  ─────────────────────────
          Γ ⊢ use e : Unit ! C ∪ {κ}
```

`(Lam)` is where effects become a promise: a closure's *own* effect is empty — building a
function does nothing — and its capture set `C` must cover everything its body may do.
`C′ ⊆ C` rather than `C′ = C` is what lets a `pub` signature reserve headroom
([ADR-0034](../decisions/0034-effect-versioning.md)); the surface reports `C ⊋ C′` as
`dead-effect` for anything not `pub` ([spec/13](../spec/13-effects.md)).

`(Use)` is the only rule that introduces a capability into a capture set. Everything else
propagates.

### Calls

```
        Γ ⊢ f : (τ̄ ; σ̄) →ᶜᶠ τ ! C_f
        Γ ⊢ eᵢ : τᵢ ! Cᵢ                  for each by-value argument
        Γ ⊢ pⱼ ▷ σⱼ    root(pⱼ) :ᵛᵃʳ _ ∈ Γ   for each inout argument
        disjoint(p̄)                       §4
        ∀ j. p̄ⱼ ∉ reads(f, ē)             §4
  (App) ──────────────────────────────────────────────────────────────
        Γ ⊢ f(ē ; p̄) : τ ! C_f ∪ ⋃ᵢ Cᵢ
```

The effect of a call is the callee's declared set plus whatever evaluating the arguments
does. Note what is *absent*: no rule lets a caller's capture set exceed the union, which
is the whole of effect transitivity.

**Effect polymorphism is parametricity, not a feature.** A function taking `g : (τ) →ᶜᵍ τ′`
has `C_g` free in its own type, so `map`'s capture set mentions its argument's. There is no
polymorphism construct in Core; [spec/13](../spec/13-effects.md)'s "pure + whatever `f`
does" is this and nothing more.

### Linearity

A `lin` binding must be consumed exactly once on every path.

```
        Γ₁ ⊢ e₁ : Res ρ ! C₁        Γ₂, x :ˡⁱⁿ Res ρ ⊢ e₂ : τ ! C₂
        x consumed exactly once in e₂
  (Res) ──────────────────────────────────────────────────────────────
              Γ₁ ⊗ Γ₂ ⊢ let x = e₁ in e₂ : τ ! C₁ ∪ C₂
```

`⊗` splits the linear part of the environment; `match` on a `Res ρ` consumes it, and
passing it by value consumes it. Passing it as an **inout** argument does not: `p̄` are
places, and a place is not a value, so nothing is moved. That is the formal content of
"`inout` borrows without consuming" ([spec/12](../spec/12-resources.md)).

---

## 3. Values are values

Core has **no reference type and no location type**. A value is inductive data; two
variables never share structure that a program can observe. Assignment substitutes:

```
⟨σ, x ← v⟩  →  ⟨σ[x ↦ v], ()⟩
```

There is no aliasing to reason about because there is nothing in the value domain that
could alias. Copy-on-write, reference counting and in-place reuse are **implementation**
of this semantics, not part of it: [design/memory.md](../design/memory.md) elides a copy
exactly when no other binding can observe the difference, which is a statement about
refinement and is stated as T3 in [§8](#8-stated-properties).

This is why the calculus is small. Every language that puts references in the value domain
pays for it in every subsequent rule.

---

## 4. Exclusivity

A place denotes storage. Two places **overlap** when one is a prefix of the other after
evaluating indices:

```
overlap(p, q)  ⟺  p ⊑ q  ∨  q ⊑ p
```

`(App)` requires:

1. **`disjoint(p̄)`** — no two inout arguments of one call overlap. `both(&p.a, &p.b)` is
   fine; `both(&xs, &xs)` is not.
2. **`p̄ⱼ ∉ reads(f, ē)`** — no *other part of the same call* reads a place passed inout,
   where `reads` is every place mentioned in the callee expression and in the by-value
   arguments, including inside closures they contain.

Condition 2 is the one that carries weight in [§5](#5-dynamic-semantics), and it must be
**total over the term syntax**: a form it does not visit is a form that can read storage
while the call holds it. The surface compiler's walker having missed four such forms — a
match guard, an `assert` message, and the bodies of `spawn` and `scope` — is exactly this
condition being checked incompletely, and it let a `List[Int]` hold `⊥`.

Indices are evaluated before the check, so `xs[i]` and `xs[j]` overlap when `i = j`. Core
takes the conservative reading: two index places into the same collection overlap unless
the indices are syntactically distinct literals. The surface compiler may do better; it
may not do worse.

---

## 5. Dynamic semantics

A store `σ` maps variables to values. Configurations are `⟨σ, e⟩`, and evaluation contexts
are left-to-right in the obvious way.

### Places, take and put

```
σ(p)              the value at p                     (defined only when it is not ⊥)

take(σ, p)   =   (σ[p ↦ ⊥], σ(p))
put(σ, p, v) =   σ[p ↦ v]
```

### The call rule

```
        f = ⟨λ(x̄ ; ȳ). e, C⟩
        (σ₁, w̄) = take*(σ, p̄)                        left to right
        ⟨σ₁ ⊎ {x̄ ↦ v̄, ȳ ↦ w̄}, e⟩  →*  ⟨σ₂ ⊎ {x̄ ↦ _, ȳ ↦ w̄′}, u⟩
        σ₃ = put*(σ₂, p̄, w̄′)
  ───────────────────────────────────────────────────────────────────
        ⟨σ, f(v̄ ; p̄)⟩  →  ⟨σ₃, u⟩
```

This is **call by value-result**, and it is the formal content of
[ADR-0003](../decisions/0003-value-semantics-inout.md)'s `f(&x)` ≡ `x = f(x_owned)`. The
value leaves the caller's storage for the duration of the call and is written back when it
returns.

`⊥` is observable in this rule and nowhere else. [§4](#4-exclusivity)'s condition 2 is what
makes it unobservable *to the program*: between `take*` and `put*`, the only code running
is the callee's body, and the callee cannot name the caller's places. The obligation this
creates is T4 in [§8](#8-stated-properties), and it is the one an implementation is most
likely to break, because the check is on the surface syntax and the guarantee is about the
runtime.

Note what the rule does **not** say: nothing about copying. `take` moves; whether the
implementation copies is invisible here, which is [§3](#3-values-are-values).

### Concurrency

A concurrent configuration is a pool of tasks and a fuel budget:

```
Π  ::=  { ι₁ ↦ ⟨σ₁, e₁, φ₁⟩, … }                     φ ∈ ℕ, fuel
```

- `spawn e` allocates `ι` with a fresh task running `e`, and yields `task ι`.
- A step of the pool picks a task with `φ > 0`, takes one step of it, and decrements `φ`.
  A task at `φ = 0` is descheduled and refuelled.
- `scope e` runs `e` and does not reduce to a value until every task spawned within it has
  retired. On any exit — value, failure, or cancellation — it cancels its children first
  and waits.
- `send`/`recv` on `chan ι` are synchronous at capacity 0 and buffered above it. A value
  sent is **moved**: `send(p, e)` takes from `p`.

Fuel is what makes preemption a *semantic* object rather than a scheduler detail, and it is
why a Wizzy program's schedule is a function of its seed. T6 in [§8](#8-stated-properties)
is the obligation that this bounds latency, and it is the one piece of this document with
no prior work to lean on.

---

## 6. Marks

Core has one more term, and it is what [ADR-0029](../decisions/0029-marked-core.md) is
about:

```
e  ::=  …  |  ✗τ                                     a mark of type τ
```

`✗τ : τ ! ∅` for every `τ`. Elaboration of a surface program that does not parse, or does
not type, produces marks where the reader wrote something unreadable — never a missing
node, and never a failure to elaborate.

```
  (Mark) ─────────────────
          Γ ⊢ ✗τ : τ ! ∅
```

Two consequences the surface depends on. Every parse tree elaborates, so a file with a
syntax error still has types, completions and effects for every part of it that is
readable. And a mark is a *leaf*: it never propagates, which is why one mistake is one
diagnostic. Reaching `✗τ` at runtime is a panic naming the type.

---

## 7. Modes

The memory analysis is stated in mode vocabulary so that results about modes transfer
(OxCaml, ICFP 2024; Lorenzen on Perceus and modes). Core does not *check* modes — it names
them, so that [design/memory.md](../design/memory.md)'s analysis has something to be an
analysis of:

| Mode | Means | Used by |
| --- | --- | --- |
| `unique` | no other binding can observe this value | copy elision, in-place reuse |
| `local` | does not escape the frame that made it | stack allocation, non-escaping closures |
| `borrowed` | reachable through a place, not owned | `inout` parameters |

A mode is a property of a *binding at a program point*, not of a type. `unique` is the one
the implementation already relies on: it is the condition under which `take*` in
[§5](#5-dynamic-semantics) can be a pointer move rather than a copy.

---

## 8. Stated properties

Obligations, in track order ([design/formal.md](../design/formal.md)). Each is
`specified` — stated precisely enough to be proved or refuted — and none is `argued` or
`mechanized`.

- **T1 Type soundness.** A well-typed Core program does not get stuck: it steps, reaches a
  value, or panics. Marks are values of their type, so a marked program is well-typed and
  T1 covers it.
- **T2 Effect soundness.** If `Γ ⊢ e : τ ! C` and `⟨σ, e⟩ →* ⟨σ′, v⟩` performing
  capabilities `K`, then `K ⊆ C`. In particular `C = ∅` implies `K = ∅`: **a bare signature
  performs no effect**, which is the claim [spec/13](../spec/13-effects.md) opens with.
- **T3 Value semantics under sharing.** The COW implementation refines this semantics: for
  every program, the implementation's observable behaviour is the calculus's. This is the
  obligation `unique` in [§7](#7-modes) discharges.
- **T4 Exclusivity.** No reduction sequence reads `⊥`. Equivalently: [§4](#4-exclusivity)'s
  conditions are sufficient for the call rule's `take*`/`put*` window to be unobservable.
- **T5 Data-race freedom.** `specified` and no more — stated here, proven nowhere,
  including here. Well-typed programs with `spawn`/`scope`/channels have no data races. Values are values ([§3](#3-values-are-values)) and channel sends move, so the
  proof obligation is that no two tasks hold places into the same storage — the concurrent
  form of T4.
- **T6 Fuel bounds.** Reduction-count preemption bounds the latency of a runnable task by a
  function of pool size and fuel budget. No prior treatment exists; this is the piece of
  the track that is a contribution rather than an application.
- **T7 Scope semantics.** `scope` exit implies child quiescence on every exit path, and the
  error selected when several children fail is a deterministic function of the schedule.

---

## 9. Elaboration

The surface elaborates into Core; the mapping is specified per chapter as each is
implemented, and the interpreter and the calculus cross-check each other. The shape:

| Surface | Core |
| --- | --- |
| `let` / `var` | `let` / `var`, modes `val` / `var` |
| `f(&x)` | `f(… ; x)` — a place argument |
| `xs.push(v)` | `push(v ; xs)` — UFCS is application; the receiver is the first parameter |
| `try e` | `match e { Ok(x) ⇒ x ; Err(y) ⇒ return Err(y) }` |
| `if` / `??` / `?.` | `match` |
| `for` | recursion over the iterable, with `break`/`continue` as labelled exits |
| `uses` clause | the capture set on the arrow |
| interpolation | applications of `show` |
| generics, traits | erased; bounds are checked before elaboration |
| `resource` | a datatype at mode `lin` |

Sugar that elaborates away is *not* in Core deliberately: a construct in the calculus is a
construct every theorem must account for.

---

## What is not here yet

- **`Shared[τ]`** ([ADR-0032](../decisions/0032-shared-acyclic.md)) — not shipped, so not
  specified. It is the one addition that will put a reference in the value domain, and
  [§3](#3-values-are-values) is the part of this document it will cost.
- **Refinements and ghost code** ([ADR-0036](../decisions/0036-verification-dial.md)) — the
  verification dial is decided and unbuilt.
- **Capability values as first-class records.** `Cap κ` is opaque here. The v0.3 capability
  runtime makes a capability a record of functions, which is what
  [spec/13](../spec/13-effects.md)'s "a user-declared effect cannot be performed" is
  waiting for.
- **Elaboration is a sketch.** [§9](#9-elaboration) is a table, not a function. Each row
  becomes a definition as its chapter is revisited, and until then the interpreter is the
  operative answer.
