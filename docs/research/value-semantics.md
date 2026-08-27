# Research: Value Semantics vs. the Deepest Prior Art

Date: 2026-08-23 · Status: findings adopted via
[ADR-0018](../decisions/0018-research-pass-refinements.md) · Normative text:
[spec/02](../spec/02-bindings-and-mutation.md), [spec/03](../spec/03-types.md),
[design/memory.md](../design/memory.md)

## A. Findings

### 1. Hylo and the mutable-value-semantics canon

Hylo (ex-Val) is the existence proof for Wizzy's core bet. Racordon et al.'s framing
([MVS paper](https://arxiv.org/abs/2106.12678)) is precise: mutable value semantics works
because **references are second-class — created implicitly only at function boundaries,
never storable** — so access lifetimes coincide with the call stack and need no names.
That single restriction is what buys "no lifetime annotations." Hylo discovered a
value-semantics language **must** also solve *accessing parts of values without copying*:
its answer is **subscripts/projections** — coroutine-like accessors yielding temporary
access to a part (`&matrix[i, j] += 1`), obeying exclusivity, unable to escape,
annotation-free. Hylo's parameter conventions map onto Wizzy: `let` ≈ by-value (optimized
to borrow), `inout` = ours, `sink` ≈ `resource` moves; `set` is an optimization detail we
skip. Swift's SE-0176 exclusivity is enforced statically for locals/inout and
*dynamically* for globals/class properties/escaping-closure captures — Swift needs the
dynamic half **only because** it has reference types and by-reference capture. **Wizzy's
no-references + capture-by-value design makes purely static enforcement sufficient** — a
major earned simplification; the closure rules below protect it.

### 2. The slice/view problem — the confirmed hole

Whole-value `inout` alone can't express: mutating `xs[i]` through a call, substring
without O(n) copy, iterate-and-mutate. Rust answers with first-class borrows (lifetimes —
rejected); Swift with COW `Slice`/`Substring` values + `_modify` accessors; Hylo with
projections. The sharp edge both hit: `swap(&xs[i], &xs[j])` — same-base disjointness is
statically undecidable (Swift inserts a dynamic check). Simplest sound v0.1 answer:
reject overlapping same-base inout paths, provide `xs.swap(i, j)`.

### 3. Closure capture by value

Capture-by-value breaks the classic stateful callback (`on_click(fn() { count += 1 })`
increments a dead copy — *silent* wrong behavior). Swift captures by reference by default
and pays with retain cycles, `[weak self]` folklore, and dynamic exclusivity checks.
Swift's SE-0035 marks the sound middle: **inout capture is fine iff the closure cannot
escape.** Hylo does exactly this; Roc shows the architectural answer for long-lived state
(no stateful closures at all — reducer-style `update: State, Event -> State`, made
in-place by Perceus). Verdict: capture-by-value is workable if (a) non-escaping HOF
closures may use inout captures, (b) escaping mutation attempts are **compile errors**
(never silent copies), (c) the reducer pattern is documented as the standard architecture.
It does not force `Shared<T>` everywhere — Roc proves an ecosystem runs without it.

### 4. Equality, ordering, floats

Rust's four-trait split (`PartialEq`/`Eq`/`PartialOrd`/`Ord`) is lawful but costly
(`f64` not `Ord` → `sort()` fails on floats, `OrderedFloat` crates, `total_cmp`
disagreeing with `==` on ±0.0). Swift made Float fully Equatable/Comparable with IEEE
semantics and NaN then breaks generic algorithms. Neither extreme is worth copying: one
`Eq`/`Ord`, finite numeric equality and ordering, no Float hashing (below). ADR-0069
records the signed-zero law that the implementation later made explicit.

### 5. Monomorphization and the VM

Monomorphization = fastest code, at compile-time/binary-size cost; Swift's witness-table
hybrid exists for ABI resilience Wizzy doesn't need. **An interpreter gains almost
nothing from monomorphized bytecode** (dispatch dominates; duplicated bytecode bloats
caches). Julia's shape — one generic definition, specialize where a compiler can exploit
it — is right. Since v0.1 generics have no bounds, they are purely parametric: type
erasure is trivially sound.

### 6. Trait system for v0.2

The coherence literature is decisive: Rust's orphan rules are restrictive but
predictable; Swift's retroactive conformance is a documented regret (duplicate
conformances → model-uniqueness violations); Scala's scoped implicits minimize
predictability. Show/Eq/Ord/Hash need no associated types. Auto-derivation
(Haskell-semantics, Go-implicitness) fits Wizzy's ethos.

## B. Cracks found

1. In-place nested update through a call (`heal(&party.members[i])`) — inexpressible.
2. Substring/slice without copying — tokenizers become quadratic.
3. Iterate-and-mutate has no idiom.
4. `swap(&xs[i], &xs[j])` — undecidable disjointness.
5. Stateful callback mutates a frozen copy — silent wrong behavior.
6. Memoization — closures can't own a growing cache.

## C. Recommendations (adopted)

1. **Inout paths + COW slices, no user-facing projection feature in v0.1.** `&xs[i]`,
   `&p.pos.x`, `&m[k]` are valid inout arguments (compiler-generated projections;
   exclusivity extends to path disjointness; overlapping same-base indexed paths
   rejected; `xs.swap(i, j)` in stdlib). `xs[a..b]` / `s[a..b]` return **slice values**
   sharing the buffer via RC (copy = count bump; mutation of a shared slice COWs;
   write-back via `xs[a..b] = seg` or inout path). `for inout x in &xs` sugar desugars
   to an index loop with a per-iteration projection; the collection is inaccessible
   inside the body. Zero annotations, no lifetimes, no escaping views.
2. **Closures: escaping = value capture only; mutating a captured variable in an
   escaping closure is a compile error.** Non-escaping closure parameters may capture
   `inout`. A closure parameter is non-escaping unless stored/returned (inferred).
   Stdlib HOFs take non-escaping closures, so `xs.for_each(fn(x) { total += x })` works.
   Document the reducer pattern for long-lived state. Do not accelerate `Shared<T>`.
3. **Eq/Ord/Float**: single `Eq` and `Ord` traits, no Partial split. `==` is structural.
   ADR-0069 later repairs the signed-zero law exposed by implementation: finite Float uses
   numeric equality and ordering, so `-0.0` and `0.0` compare equal. **Float gets no
   `Hash`**; v0.2 map keys = any type with derived Eq+Hash, mechanically excluding Float.
4. **VM generics: type-erased execution** with uniform value representation; dictionary
   passing when trait bounds land (v0.2); monomorphization reserved for the AOT/native
   backend where it pays.
5. **v0.2 traits: Rust-style coherence** (one impl per (trait, type); impls only in the
   module owning the trait or the type; no overlap/specialization; generic params only,
   associated types deferred) + **automatic structural derivation** of Show/Eq/Ord/Hash
   for every struct/enum whose components conform; an explicit impl in the owning module
   replaces the derived one. `resource` types derive nothing.

## D. Sources

Hylo: [subscripts](https://docs.hylo-lang.org/language-tour/subscripts), [functions & conventions](https://docs.hylo-lang.org/language-tour/functions-and-methods), [discussion #736](https://github.com/orgs/hylo-lang/discussions/736) ·
[Racordon et al., MVS](https://arxiv.org/abs/2106.12678) ·
Swift: [SE-0176](https://github.com/swiftlang/swift-evolution/blob/main/proposals/0176-enforce-exclusive-access-to-memory.md), [Swift 5 exclusivity](https://www.swift.org/blog/swift-5-exclusivity/), [SE-0035](https://github.com/JaviSoto/swift-evolution/blob/master/proposals/0035-limit-inout-capture.md), [for-inout pitch](https://forums.swift.org/t/inout-variables-in-for-in-loops/61380), [retroactive-conformance regret](https://belkadan.com/blog/2021/11/Swift-Regret-Retroactive-Conformances/) ·
Roc: [functional](https://www.roc-lang.org/functional) ·
Rust: [PartialOrd/total_cmp](https://doc.rust-lang.org/std/cmp/trait.PartialOrd.html), [orphan rules](https://github.com/ixrec/rust-orphan-rules/blob/master/README.md), [generics bloat](https://internals.rust-lang.org/t/reducing-generics-bloat/6337) ·
[Hume, generics models tour](https://thume.ca/2019/07/14/a-tour-of-metaprogramming-models-for-generics/) · [Julia dispatch](https://arxiv.org/pdf/1808.03370) · [coherence survey](https://arxiv.org/pdf/2502.20546)
