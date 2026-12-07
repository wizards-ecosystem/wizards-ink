# ADR-0206: A graph domain is a tagged value whose handles are checked positions

- Status: accepted
- Date: 2026-11-15
- Extends: [ADR-0131](0131-identity-lives-in-an-owned-graph-domain.md) (fixes the handle spelling,
  the method surface and the laws it left to the M3 design),
  [ADR-0140](0140-teardown-retires-through-bounded-synthetic-turns.md) (a domain's slots drain by
  cursor under the per-turn bound) and [ADR-0027](0027-serialization.md) (the encodings of
  `Handle`, `Link`, `Arena` and `Graph`)
- Amends: [ADR-0131](0131-identity-lives-in-an-owned-graph-domain.md) in the seven sentences quoted
  in item 15 of the Decision: the handle bullet's "meaningful only against the arena it came from",
  the interior-reference and scoped-mutation bullets, the serialization bullet, the `Graph` bullet's
  "adds no mechanism", and the component-boundary and concurrency sentences of its Interactions,
  with the `update` sketch of its Program; by its note of 2026-11-16 ([ADR-0213](0213-ten-corrections-close-the-m3-records-audit.md)), also its
  Acceptance's "a persistence round-trip that remaps handles explicitly" and the `Graph` bullet's
  traversal clause
- Amended by: [ADR-0213](0213-ten-corrections-close-the-m3-records-audit.md) (`remove_node` moves the incident links' payloads out for every `E`; a
  domain that is `Copy` and `Transfer` but not `Data` crosses by copy, a gap inherited from spec
  chapter 11)
- Reaffirms: [ADR-0178](0178-standard-library-gaps-are-decided-per-gap.md) items 3 and 5, and
  answers the place question that item 3 and
  [ADR-0181](0181-for-inout-leaves-the-language.md) left to this design: no call yields a place
- Closes: the graph-domain row of the [decision points](../../ROADMAP.md#decision-points), and
  rewords three of G-096's paired scenarios

## Problem

ADR-0131 commits an owned graph domain, `Arena<T>` with typed generational handles and a
`Graph<Node, Edge>` layer, and leaves its spelling, its method surface and a list of laws to the M3
design: cross-domain identity, validity across value-semantic copies, divergent insertions,
generation exhaustion, stale lookup, nested updates, callbacks and suspension inside an update,
interior references, payload ownership, retirement against reclamation, serialization with explicit
remapping, tasks, and the native and component boundaries. It also leaves open whether a call may
yield a place, as one mechanism for `Map` and `Arena`.

Three of those laws are where generational arenas from languages with references do not carry over
to a language whose values do not alias:

- what a handle means after `let b = a`, when the domain is a value and the copy is not an event
  either side can observe;
- whether a handle from one domain is refused by another, when the obvious mechanism, an identity
  minted at construction, is a hidden global the roadmap excludes ("a random or global identity
  mechanism that contradicts purity, determinism or serialization is not a candidate");
- how a write reaches one slot when no binding may hold the inside of a domain.

One of G-096's paired scenarios, "an insertion made after the copy is distinguishable across them",
cannot hold in its two-sided reading under any pure design, and the record has to say so rather than
let the acceptance line stand.

## Program

The compiler is the program ADR-0131 names. The rehearsal in
[generated/selfhost/src/checker.wzi](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11-15-m2/generated/selfhost/src/checker.wzi) keeps its symbols in
`signatures: Map<String, Signature>` and `scopes: List<Map<String, Ty>>`; stage 0 keeps its symbol
graph in vectors indexed by integer ids
([crates/wizc/src/check/world.rs](../../crates/wizc/src/check/world.rs)) and its incremental records
in generational slots that retire at exhaustion
([crates/wizc/src/db/arena.rs](../../crates/wizc/src/db/arena.rs)). In this record's spelling the
symbol graph is:

```wzi no-parse
struct Symbol {
    name: String
    parent: Option<Handle<Symbol>>
    callers: List<Handle<Symbol>>
}

fn record_call(symbols: inout Arena<Symbol>, caller: Handle<Symbol>, callee: Handle<Symbol>) {
    symbols[callee].callers.push(caller)
}

fn main() uses io {
    var symbols = Arena<Symbol>(tag: 1)
    let module = symbols.insert(Symbol(name: "main", parent: None, callers: []))
    let f = symbols.insert(Symbol(name: "f", parent: Some(module), callers: []))
    record_call(&symbols, f, f)
    print("{symbols[f].name} has {symbols[f].callers.len()} caller")   // f has 1 caller
}
```

`record_call(&symbols, f, f)` closes a cycle, a recursive function, and nothing counts it. The
write is the index place `symbols[callee]`, which replaces ADR-0131's `symbols.update(callee,
fn(node) { ... })` sketch.

G-096's paired scenarios are the worked examples, one program each. None of them parses today:
`Arena`, `Handle`, `Graph` and `Link` arrive at M6, so every block is `no-parse`. The blocks below
assume the `Symbol` declaration above and the `Scope` declaration of the payload-type program, and
the results in the comments follow from the laws in the Decision.

**A handle issued before a copy resolves in both copies.**

```wzi no-parse
fn before_copy() uses io {
    var a = Arena<String>()
    let root = a.insert("root")
    let b = a
    print("{a[root]} {b[root]}")                                    // root root
}
```

**One-sided divergence is exact.** An insertion made after the copy by one of the copies does not
resolve in the other.

```wzi no-parse
fn one_sided() uses io {
    var a = Arena<String>()
    let _ = a.insert("root")
    let b = a
    let left = a.insert("left")
    print("{a.contains(left)} {b.contains(left)} {b.get(left)}")    // true false None
}
```

**Two-sided divergence is indistinguishable.** Two copies that each insert fill the same lowest
vacant slot at the same generation, so their handles are equal.

```wzi no-parse
fn two_sided() uses io {
    var a = Arena<String>()
    let _ = a.insert("root")
    var b = a
    let left = a.insert("left")
    let right = b.insert("right")
    print("{left == right} {a[left]} {b[left]}")                    // true left right
}
```

**Removal followed by reuse is stale.**

```wzi no-parse
fn reuse() uses io {
    var names = Arena<String>()
    let old = names.insert("temp")
    let _ = names.remove(old)
    let fresh = names.insert("next")
    print("{old} {fresh}")
    // Handle(tag: 0, slot: 0, generation: 1) Handle(tag: 0, slot: 0, generation: 2)
    print("{names.contains(old)} {names.get(old)} {names[fresh]}")  // false None next
    print(names[old])
    // panics: stale handle Handle(tag: 0, slot: 0, generation: 1) into names: Arena<String>:
    // slot 0 is at generation 2
}
```

**Generation retirement.** A slot whose generation cannot advance again is retired and never reused.
The loop runs 2^32 - 2 times.

```wzi no-parse
fn retire() uses io {
    var counts = Arena<Int>()
    let first = counts.insert(0)
    var h = first
    for _ in 0..4_294_967_294 {
        let _ = counts.remove(h)
        h = counts.insert(0)
    }
    print("{h}")                       // Handle(tag: 0, slot: 0, generation: 4294967295)
    let _ = counts.remove(h)           // slot 0 cannot advance again, so it retires
    let next = counts.insert(1)
    print("{next} {counts.contains(first)} {counts.len()}")
    // Handle(tag: 0, slot: 1, generation: 1) false 1
}
```

**A tag mismatch is rejected.** A domain rebuilt with another tag refuses every handle of the old
one, although slot 0 at generation 1 exists in both. Untagged domains share one coordinate space,
which is the cost of omitting the tag.

```wzi no-parse
fn rebuilt() uses io {
    var before = Arena<String>(tag: 1)
    let entry = before.insert("main")
    var after = Arena<String>(tag: 2)
    let _ = after.insert("helper")
    print("{before[entry]} {after.contains(entry)} {after.get(entry)}")   // main false None

    var untagged = Arena<String>()
    let other = untagged.insert("x")
    var unrelated = Arena<String>()
    let _ = unrelated.insert("y")
    print(unrelated[other])            // y: both domains have tag 0

    print(after[entry])
    // panics: stale handle Handle(tag: 1, slot: 0, generation: 1) into after: Arena<String>:
    // the handle's tag is 1 and the domain's is 2
}
```

**A payload-type mismatch is a type error.**

```wzi no-parse
struct Scope {
    depth: Int
}

fn name_of(symbols: Arena<Symbol>, s: Handle<Scope>) -> String {
    symbols[s].name    // error[type-mismatch]: Arena<Symbol> is indexed by Handle<Symbol>, not Handle<Scope>
}
```

**A nested update** goes through the slot as a place, by assignment, a path, or an `inout` argument.

```wzi no-parse
fn rename(symbol: inout Symbol, name: String) {
    symbol.name = name
}

fn nested() uses io {
    var symbols = Arena<Symbol>()
    let module = symbols.insert(Symbol(name: "main", parent: None, callers: []))
    let f = symbols.insert(Symbol(name: "f", parent: Some(module), callers: []))
    symbols[module].callers.push(f)
    rename(&symbols[f], "g")
    print("{symbols[f].name} {symbols[module].callers.len()}")      // g 1
}
```

Passing `&symbols[module]` and `&symbols[f]` to one call is `exclusivity`, as `&xs[i], &xs[j]` is.

**A linear payload closes in descending slot order** when its domain is abandoned.

```wzi no-parse
resource Lamp {
    name: String
}

fn close(lamp: Lamp) uses io {
    match lamp {
        Lamp(name: name) => print("closed {name}")
    }
}

fn lights() uses io {
    var lamps = Arena<Lamp>()
    let key = lamps.insert(Lamp(name: "key"))
    let fill = lamps.insert(Lamp(name: "fill"))
    let back = lamps.insert(Lamp(name: "back"))
    if let Some(lamp) = lamps.remove(fill) {
        close(lamp)                                                 // closed fill
    }
    print("{lamps.contains(key)} {lamps.contains(back)} {lamps.len()}")   // true true 2
}                                                                   // closed back, closed key
```

**A round trip preserves coordinates, and a merge remaps them.** The saved domain reads back equal,
coordinates, generations and tag included. Merging it into a live domain with another tag moves each
node to a new coordinate, and the merge rewrites the handles inside the payloads through an ordinary
`Map<Handle<Note>, Handle<Note>>`. That map has no JSON encoding, because only `Map<String, V>`
encodes ([spec/10](../spec/10-traits.md#derived-json)), so it is built where the merge happens.

```wzi no-parse
import std.json

struct Note {
    text: String
    links: List<Handle<Note>>
}

fn load(text: String) -> Result<Arena<Note>, json.Error> {
    json.parse(text)
}

fn merge(live: inout Arena<Note>, loaded: Arena<Note>) -> Map<Handle<Note>, Handle<Note>> {
    var moved = Map<Handle<Note>, Handle<Note>>()
    for (old, note) in loaded {
        moved[old] = live.insert(note)
    }
    for (_, fresh) in moved {
        var links = List<Handle<Note>>()
        for link in live[fresh].links {
            if let Some(target) = moved[link] {
                links.push(target)
            }
        }
        live[fresh].links = links
    }
    moved
}

fn main() uses io {
    var saved = Arena<Note>(tag: 1)
    let first = saved.insert(Note(text: "first", links: []))
    let second = saved.insert(Note(text: "second", links: [first]))
    saved[first].links.push(second)
    let text = json.write(saved)

    var live = Arena<Note>(tag: 2)
    let _ = live.insert(Note(text: "already here", links: []))
    match load(text) {
        Ok(loaded) => {
            print("{loaded == saved} {loaded[second].text}")         // true second
            let moved = merge(&live, loaded)
            print("{moved[second]} {live.contains(second)}")
            // Some(Handle(tag: 2, slot: 2, generation: 1)) false
        }
        Err(e) => print(json.message(e))
    }
}
```

**Task transfer.** A domain of `Data` payloads crosses to a task by copy, and a handle crosses with
it as data. The task's copy does not see the parent's later write.

```wzi no-parse
fn depth_of(scopes: Arena<Scope>, at: Handle<Scope>) -> Int {
    scopes[at].depth
}

fn transfer() uses io {
    var scopes = Arena<Scope>(tag: 1)
    let inner = scopes.insert(Scope(depth: 1))
    let seen = scope {
        let t = spawn depth_of(scopes, inner)
        scopes[inner].depth = 5
        t.join()
    }
    print("{seen} {scopes[inner].depth}")                           // 1 5
}
```

## Decision

**An `Arena<T>` is an ordinary value whose handles are positions in it: a tag the program names, a
slot and a generation. A handle resolves only in a domain of equal tag that holds a live node at that
slot and generation, and every access checks all three. A slot is read and written through the index
place `a[h]` that `List` and `Map` already have, no call yields a place, and `Graph<N, E>` is a
prelude type over two arenas with the same index places.** The laws:

1. **Construction and the tag.** `Arena<T>(tag: Uint32 = 0)` constructs an empty domain. The tag is
   one defaulted parameter, so the existing rules for labels and defaults
   ([spec/05](../spec/05-functions.md#argument-labels-and-defaults)) give `Arena<Symbol>()`,
   `Arena<Symbol>(tag: 7)` and `Arena<Symbol>(7)`, and a literal tag takes `Uint32` from the
   parameter. It is one constructor, like `List<T>()`, rather than a second name for the tagged
   case, and the default is the compile-time constant the rules require. Programs in this
   repository write the label. The tag is part of the domain's value: it is copied, compared,
   hashed, shown and serialized with it. Untagged domains of one payload type share one coordinate
   space; a program that keeps several apart gives each a tag, such as a module number or a
   revision.
2. **Handles.** `Handle<T>` is a sealed prelude type: three `Uint32` values, the tag of the domain
   that issued it, a slot and a generation. It has no constructor, no fields and no patterns outside
   the prelude, as `Stride` has none
   ([spec/04](../spec/04-expressions-and-control-flow.md#ranges)). It is `Copy`, `Data`, `Transfer`,
   `Eq`, `Ord` (by tag, then slot, then generation), `Hash` and `Show` whatever `T` is, and `Show`
   renders `Handle(tag: 0, slot: 3, generation: 1)`. It is not `opaque`: an opaque type derives none
   of `Show`, `Eq`, `Ord`, `Hash` or `Data` outside its module and is not `Transfer`
   ([spec/09](../spec/09-modules.md#opaque-public-types)), and a handle needs all of them to be a
   map key, a set element, a message and a diagnostic. A handle is not a capability and carries no
   authority: `insert` issues one, decoding can produce any one, and every access checks it.
3. **Surface.**
   - `a.insert(v) -> Handle<T>` stores `v` and issues its handle.
   - `a.remove(h) -> T?` moves the payload out and answers `None` for a stale handle.
   - `a.get(h) -> T?` copies the payload out and requires `T: Copy`, by
     [ADR-0082](0082-linearity-is-structural.md)'s rule that a query never copies out a linear
     element.
   - `a.contains(h) -> Bool` and `a.len() -> Int` take the domain `read`; `len` counts live nodes.
   - `a.handles() -> List<Handle<T>>` lists the live handles in ascending slot order.
   - `for (h, node) in a` visits the live nodes in ascending slot order, the `List` rule, and
     consumes a linear domain. `Arena` joins `for`'s closed iterable set
     ([spec/04](../spec/04-expressions-and-control-flow.md)) when G-096 ships.
   - `a[h]` follows the rules `xs[i]` follows on a list of the same element type: as a value it
     copies the payload out, needs `T: Copy`, and panics on a stale handle; as a place it is
     `a[h] = v`, a path such as `a[h].callers.push(x)`, or the `inout` argument `&a[h]`.
4. **Copies.** `let b = a` copies the domain, tag, coordinates and generations included.
   - A handle issued before the copy resolves in both.
   - A handle one copy issues afterwards resolves in the other only if the other has itself filled
     that coordinate.
   - Two copies that each insert once fill the same coordinate, so their handles are equal. Under
     value semantics a copy is not an event either value can observe
     ([ADR-0003](0003-value-semantics-inout.md), [spec/02](../spec/02-bindings-and-mutation.md)),
     and `insert` is a pure function of the domain and the payload, so two equal domains that insert
     equal payloads must issue equal handles. No pure design separates two-sided divergence; this
     one separates the one-sided case exactly, and a tag separates domains the program built apart.
5. **Allocation is canonical.** `insert` takes the lowest vacant slot at that slot's current
   generation, and otherwise appends a slot at generation 1. A domain's state is therefore its tag
   and, per slot, its generation and whether it is live, vacant or retired, with its payload; it does
   not depend on the order of earlier removals. `Eq` and `Hash` are over that state, so equal domains
   are interchangeable under every operation, and equal slot tables encode to the same slot table. A
   payload's own encoding keeps its own caveats: a `Map` writes in insertion order, and `-0.0` equals
   `0.0` but shows its sign ([spec/10](../spec/10-traits.md)).
6. **Generations.**
   - A slot's generations are `Uint32` values from 1. `remove` advances the generation of the slot it
     vacates, so a vacant slot is always at generation 2 or more.
   - A remove that would advance a slot past 2^32 - 1 **retires** it instead. A retired slot is
     never reused, so a handle that went stale stays stale. This is stage 0's rule
     ([crates/wizc/src/db/arena.rs](../../crates/wizc/src/db/arena.rs), the remove path), and it
     costs one slot per 2^32 - 1 removals from that slot.
   - A domain holds at most 2^32 - 1 slots, retired ones included. An insert with no vacant slot and
     no room panics with `arena full`, naming the place.
7. **Stale access.** A handle is live in a domain when its tag equals the domain's, its slot exists,
   and that slot is live at the handle's generation. Every access path checks this, in that order.
   - `get`, `contains` and `remove` answer `None`, `false` and `None`.
   - `a[h]`, a path through it and `&a[h]` panic, naming the handle, the place, its type and the
     first check that failed: `the handle's tag is 1 and the domain's is 2`, `slot 7 does not exist`,
     `slot 3 is at generation 2`, or `slot 3 is retired`.
   - `&a[h]` is checked when exclusive access begins, after every argument is evaluated
     ([ADR-0136](0136-six-ergonomic-changes-close-the-syntax-faucet.md) item 1).
8. **Places.**
   - Nested updates are index places: `&a[h].f[i]` is an `inout` path, and the VM's `WritePath`
     gains one hop kind, the slot, copying any shared hop once as it does for list and map hops
     ([design/memory.md](../design/memory.md#engine-design)).
   - Exclusivity is unchanged: two indexed places into one domain in one call are refused, as
     `&xs[i], &xs[j]` are, and `a[x].depth = a[y].depth + 1` compiles because the right side is read
     first.
   - A scoped update is an `inout` call on `&a[h]`. It may suspend, fail with `try`, call closures
     and be cancelled as any `inout` call may: it writes back on every return and never on panic,
     cancellation or termination, and the frame that took the place closes what it holds
     ([spec/12](../spec/12-resources.md)). A closure written in the arguments may not capture the
     domain, by the existing exclusivity rule. No other task can see the domain, because it is a
     value, so there is no lock and no runtime exclusivity check.
   - There are no interior references. A read copies out, sharing storage copy-on-write, and a place
     lives for one statement or one call.
   - **No call yields a place.** `List`, `Map`, `Arena` and `Graph` are the prelude types with an
     index place, and that is one mechanism with one lowering. A map entry stays `insert_if_absent`
     plus `m[k]` (ADR-0178 item 3). A user type exposes a place by exposing a field path.
9. **Payloads and resources.**
   - `T` may be any type. `Arena<T>` has `Show`, `Eq`, `Hash`, `Data`, `Transfer` and `Copy` exactly
     when `T` does, and is linear exactly when `T` is. It has no `Ord`, as `Map` has none: an order
     over vacancies and generations means nothing. `Show` renders the tag and every slot with its
     generation, so two unequal domains never show alike: `Arena(tag: 0, [0@2: "next", 1@3:
     vacant, 2: retired])`.
   - Abandoning a linear domain closes its live payloads in descending slot order, on every
     abandonment, as a list closes back to front ([spec/12](../spec/12-resources.md)). A `for` over a
     linear domain that leaves early closes the payloads it did not reach in descending slot order.
   - The heap stays acyclic. A payload that holds a function, a task or a channel makes the domain
     neither `Data` nor `Transfer`, and `Channel`, `Task` and `supervise` need `Transfer` while
     `Shared` needs `Data`, so a domain that holds an identity can never be installed behind one.
10. **Retirement and reclamation.**
    - *Logical retirement* is the release of the domain value's last owner, in one step, which is
      ADR-0131's meaning, kept.
    - *Reclamation* is a drain. The slots join the per-task deferred queue as a cursor, and each
      occupied slot costs one unit of the per-turn budget (`DEFERRED_DROP_BUDGET`, 256 today), with
      its payload's own children following the ordinary drain. No turn's work grows with the size of
      a domain, every path is bounded, and teardown uses ADR-0140's synthetic turns.
    - The runtime counters gain `domains_retired`, counted at the release, and
      `domain_slots_reclaimed`, counted as the cursor advances. `deferred`, `max_deferred_batch` and
      `unbudgeted_drained` keep their meanings, so the two are observed apart.
11. **Serialization.** A handle encodes as its three numbers wherever it appears, inside the domain
    or outside it: `{"tag":0,"slot":3,"generation":1}`, and a `Link` the same way. A domain encodes
    whole, as its tag and every slot in order, live, vacant or retired:
    `{"tag":1,"slots":[{"generation":2,"value":"next"},{"generation":3},{"generation":0}]}`, where a
    live slot carries its payload under `value` and a retired slot is written at generation 0, the
    representation stage 0 uses. A graph is `{"tag":...,"nodes":[...],"links":[...]}`, two slot
    lists, where a live link also carries its `source` and `target` handles. These follow
    [ADR-0027](0027-serialization.md)'s structural rule as the other standard types do: a handle or
    link has its encoding as `Int` does, and an arena or graph has one when its payloads do, as
    `List<T>` does, which for a struct or enum payload means its declaring module imports `std.json`
    ([ADR-0161](0161-json-encodings-are-derived-where-std-json-is-imported.md)).
    The decoder validates the domain image's own invariants and rejects a malformed image with a
    path, such as `slots[1]: a vacant slot is at generation 1`: the tag and every generation fit
    `Uint32`; there are at most 2^32 - 1 slots; a slot with a `value` is at generation 1 or more; a
    slot without one is retired at generation 0 or vacant at generation 2 or more; every payload
    decodes as `T`; and in a graph every live link's endpoints are live nodes of the same graph. It
    does not verify handles. Goose verifies every pool-relative reference in `from_bytes` because its
    references are dereferenced unchecked afterwards; a Wizzy handle is checked on every access, so a
    handle that names nothing, or a node removed before the save, is a legal value that answers
    `None` after the load as before it. Moving nodes into another domain is ordinary code with a
    `Map<Handle<T>, Handle<T>>`, the round-trip program above; there is no language-level
    renumbering.
12. **Tasks.**
    - A domain crosses a task boundary as a value: copied when `Data`, moved when linear and
      `Transfer` ([ADR-0132](0132-a-resource-may-move-between-tasks-atomically.md)).
    - A handle crosses as data. It resolves only for a receiver holding a domain of equal tag that
      issued that coordinate.
    - A live domain two tasks use is actor state at M6
      ([ADR-0135](0135-ordinary-concurrency-is-tasks-values-moves-and-actors.md)), and
      `Shared<Arena<T>>` is well formed exactly when `T` is `Data`
      ([ADR-0071](0071-identity-payloads-require-data.md)). No written `Data` bound is restored for
      it ([ADR-0175](0175-five-cuts-give-each-job-one-spelling.md) item 5).
13. **Native and component boundaries.** `Arena`, `Handle`, `Graph` and `Link` are outside
    [ADR-0195](0195-a-native-binding-is-a-contract-called-through-a-closed-shape-table.md)'s shape
    table and outside [ADR-0196](0196-a-component-is-instantiated-with-wizzy-callables-and-nothing-else.md)'s
    crossing set, so either boundary refuses them with `unsupported-boundary`, reason `shape`, until
    a record gives one of them a lowering. A program that needs a domain on the other side encodes it
    first; the encoded `String` crosses.
14. **Graph.** `Graph<N, E>(tag: Uint32 = 0)` is a prelude type made of two arenas, one of nodes and
    one of links, under one tag. A link's handle is `Link<N, E>`, sealed like `Handle` and typed by
    both parameters, so a link of one graph type is a type error in another.
    - `g.add_node(v) -> Handle<N>`; `g.remove_node(n) -> N?` also removes every incident link and
      requires `E: Copy`, by `insert_if_absent`'s rule, because it would otherwise abandon their
      payloads; a graph with linear link payloads disconnects them first.
    - `g.connect(source, target, v) -> Link<N, E>` panics, as `a[h]` does, when either endpoint is
      stale; `g.disconnect(l) -> E?`.
    - `g.node(n) -> N?` and `g.link(l) -> E?` require `Copy`; `g.contains_node(n)` and
      `g.contains_link(l)` answer `Bool`.
    - `g.source(l)` and `g.target(l)` answer `Handle<N>` and panic on a stale link.
      `g.outgoing(n)` and `g.incoming(n)` answer `List<Link<N, E>>` in ascending link-slot order and
      panic on a stale node. `g.nodes()` and `g.links()` list the live handles in ascending slot
      order; `g.node_count()` and `g.link_count()` count them.
    - `g[n]` and `g[l]` are index places with every rule of `a[h]`.
    - A graph's state is its two arenas; adjacency is derived from the links, so a decoded graph
      validates that every live link's endpoints are live nodes of the same graph and rebuilds
      adjacency. Its traits follow `Arena`'s, it has no `Ord`, `for` does not iterate it, and
      abandoning a linear graph closes its links and then its nodes, each in descending slot order.
    - Every operation is iterative. Traversal is user code with a `List` or a `Deque` as its stack,
      and there are no algorithm helpers (ADR-0178 item 5).
    - `Graph` is in the prelude because a library type written in Wizzy cannot define an index place.
      Written in Wizzy over `Arena<NodeRecord<N>>` it could offer neither `g[n]` nor a `Handle<N>`.
      A `Handle<N>` from a graph and one from an `Arena<N>` of equal tag share a coordinate space.
15. **Amendments to ADR-0131.** Each sentence below is replaced as stated; the rest of ADR-0131
    stands.
    - "Handles are values: a slot index and a generation, `Copy` and `Data`. ... it is meaningful only
      against the arena it came from." A handle is a tag, a slot and a generation, and "meaningful
      only against the arena it came from" is enforced by the tag: a handle resolves in a domain of
      equal tag, which is its own domain, a copy of it, or a domain the program gave the same tag.
    - "A read hands out a value; a write is an exclusive element projection scoped to the call, the
      mechanism ADR-0106 fixed for lists". ADR-0106 is superseded by ADR-0181. The write is the index
      place `a[h]`, by assignment, a path or an `inout` argument, the mechanism `xs[i]` uses.
    - "the arena is mutated through an `inout` place or a scoped update on one slot". There is no
      scoped-update call; `a[h]` is the one place. The Program's `symbols.update(callee, fn(node)
      { ... })` sketch is replaced by `symbols[callee].callers.push(caller)`.
    - "a bare handle has no serialized form outside its domain, so no serialized value ever carries an
      index into a domain the reader does not hold." A handle encodes as its three numbers wherever
      it appears, and a reader whose domains have other tags gets handles that answer `None`.
      Remapping is the ordinary code of item 11.
    - "`Graph<Node, Edge>` is a standard-library layer over `Arena<T>` ... It adds no mechanism the
      arena does not have." `Graph<N, E>` is a prelude type over two arenas. It adds no mechanism
      beyond the index place the arena has, and it is in the prelude because a library type cannot
      define one.
    - Interactions, native and component boundaries: "a domain crosses a component boundary by copy,
      as every value does under ADR-0026". ADR-0196's crossing set has no row for a domain, so the
      boundary refuses it as item 13 says.
    - Interactions, concurrency: "a handle sent through a channel is data, meaningful only to a
      receiver holding the same domain". It is meaningful to a receiver holding a domain of equal tag
      that issued that coordinate.

## Rejected

- **The position law with no identity.** A handle is a slot and a generation, and any domain of the
  payload type that holds that coordinate resolves it. It needs no tag and no word per handle. But a
  domain rebuilt for a new revision restarts at slot 0, generation 1, and every handle still held
  from the old revision resolves, silently, to whatever now sits there; the same happens across
  per-module domains of one payload type. Distinct payload types cannot help when the number of
  domains is dynamic. That is the "silent wrong answer" ADR-0131 rejected DIY ids for, returned
  inside the mechanism meant to remove it.
- **A minted identity** (a per-task counter, or a process-wide counter as the `id-arena` crate
  uses). It rejects unrelated domains without the program naming them, but `Arena<T>()` stops being
  a value constructor: equal arguments yield values that behave differently, so the optimizer may
  not merge or hoist two constructions, and a memoized query result in the compiler's incremental
  store ([ADR-0143](0143-the-compiler-owns-its-incremental-state.md)) differs from a recomputed one.
  `==` must either include the identity, making two empty domains unequal, or exclude it, making
  equal values not interchangeable, and decoding must mint again. It is the global mechanism the
  roadmap excludes, and copies still share it.
- **Generative brands** (GhostCell, the `indexing` and `generativity` crates, Cyclone regions). Exact
  at no runtime cost, but every struct that stores a handle carries a brand parameter scoped to a
  closure, which is lifetime syntax under another name, and Wizzy has none
  ([design/memory.md](../design/memory.md)).
- **Payload digests**, a hash of the payload stored in each handle and slot. Probabilistic in a
  language whose stale access is checked, O(payload) on every insert, undefined for payloads without
  `Hash` such as resources and closures, and still blind to two copies that insert equal payloads.
- **A required tag.** Every construction would name a tag, including the many programs with one
  domain, for a check those programs cannot use. The default keeps the one-domain case as short as
  `List<T>()` and leaves the cost of omitting the tag with the programs that hold several.
- **An anchoring rule for handle encodings**, under which a handle encodes only beside the one domain
  that anchors it. It picks the wrong anchor when a payload holds a domain of its own type, refuses
  composite keys and handles into one element of a list of domains, and makes whether
  `Handle<T>: json.Json` holds depend on the surrounding type, against ADR-0027's one encoding per
  type and spec/10's one conformance answer in every module.
- **Verifying handles on decode**, Goose's pass. Requiring each handle to be live rejects values that
  are legal in memory: a node that holds a handle to a node removed before the save writes and then
  fails to read, and the round trip breaks. Requiring only that each handle could have been issued,
  its slot in range and its generation at or below the slot's, keeps the round trip but still needs
  to know which domain each handle belongs to, which is the anchoring rule above, and it buys only
  the residual named under Revisit if.
- **A place-yielding declaration** (Hylo subscripts, Swift's yielding accessors of SE-0474), as one
  mechanism for `Map`, `Arena` and user types. It reopens the grammar
  [ADR-0136](0136-six-ergonomic-changes-close-the-syntax-faucet.md) closed, and it needs a
  yield-once rule and a coroutine lowering that `WritePath` avoids. Its demand here is the prelude's
  own collections, which already have the index place, and `Graph`, which the prelude takes instead.
- **`Graph` as a library written in Wizzy over `Arena`.** It cannot define `g[n]`, and its handles
  would be `Handle<NodeRecord<N>>`, an implementation type in every signature.
- **A closure update**, ADR-0131's `a.update(h, fn(node) { ... })` sketch. It is a second spelling of
  the place `a[h]`, `try` and `return` inside the closure do not leave the caller, and it runs a
  callback inside a held slot.
- **Wrapping generations** (`slotmap`, EnTT). A stale handle matches again after 2^32 reuses of its
  slot, which is the wrong answer the generation exists to prevent. Retirement costs one slot per
  2^32 - 1 removals and keeps the law exact.
- **A last-in first-out free list.** O(1) rather than O(log v) per insert and remove, but a domain's
  equality and its encoded image would then depend on the order of earlier removals.
- **`opaque` handles.** An opaque type has none of the traits a handle needs across modules, as item 2
  says.

## Interactions

- **Memory:** the ordinary heap stays a DAG. A domain is one heap node, its payloads are its children,
  and no count lives inside it. A copy is O(1), and the first write to a shared domain copies its slot
  table, one count per payload. Reclamation is the cursor drain of item 10.
- **Effects:** none. Every operation is pure and deterministic, and the tag is an argument.
- **Authority:** none. A handle is not a capability; item 2.
- **Concurrency:** item 12. T5 in the [formal design](../design/formal.md) is unaffected, because no
  slot is a place of its own.
- **Tooling:** `wzi explain-memory` reports a domain as one allocation with its live, vacant and
  retired slot counts, and each slot hop a write uniquifies. The stale-handle and `arena full` panics
  name the place. No diagnostic code is added; a payload-type mismatch is `type-mismatch`.
- **Native and component boundaries:** item 13.
- **Self-hosting:** the M4 compiler's route is
  [ADR-0207](0207-the-m4-compiler-uses-typed-ids-until-arenas-land-at-m6.md).

## Migration status

The design is fixed before the Foundation Baseline, at M3, and implemented at M6 as prelude types at
that language level, as ADR-0131 states. Until then `Arena`, `Handle`, `Graph` and `Link` are ordinary
user names, which [ADR-0122](0122-the-freeze-covers-what-compiles.md) places in its third case, and
a program that declares one keeps its own, because a module's declaration shadows the prelude's. No
program changes meaning. The specification gains these types, their trait row and `Arena` in `for`'s
iterable set with G-096, not before.

## Acceptance

Research gate G-096 at M6, with the programs above as its paired scenarios. Three of its lines are
reworded in [ROADMAP.md](../../ROADMAP.md) by this record:

- "an insertion made after the copy is distinguishable across them" becomes "an insertion made after
  the copy by one of the copies does not resolve in the other", with the statement that two copies
  which each insert are indistinguishable under any pure design;
- "an unrelated domain with a matching slot and generation is rejected" becomes "an unrelated domain
  built with a different tag, with a matching slot and generation, is rejected";
- "a persistence round trip remaps handles explicitly" becomes "a persistence round trip preserves
  coordinates, and merging a loaded domain into a live one remaps handles explicitly".

The rest stands: a handle issued before a copy resolves in both, removal followed by reuse is stale,
and logical retirement (`domains_retired` at the release) is observed apart from bounded reclamation
(`domain_slots_reclaimed` advancing with `max_deferred_batch` within the bound and
`unbudgeted_drained` at 0).

## Rationale

Wizzy's values do not alias, so a handle can only mean a position. Positions survive copies for free,
serialize as data and keep the constructor a value constructor. Persistent vectors give their indices
the same meaning across versions, and they too let two divergent versions issue the same index. What
the bare position law lacks is a way to tell domains apart, and the compiler's dominant hazard is
exactly that: a handle that survives a rebuild of its domain. A tag the program names gives that
check without a hidden supply: it is an argument, so construction stays pure, equality stays
interchangeability, and the tag serializes with the value. It costs one `Uint32` per handle.

The kind confusion compilers meet most often, a scope handle used as a symbol handle, is caught by
the payload type, as Cranelift's entity references and `slotmap`'s key types catch it. Retiring
exhausted slots is what stage 0 already does. The index place exists, so arenas add one hop kind
rather than a second mechanism, and the place question ADR-0178 and ADR-0181 deferred has its answer
in that: every place the prelude needs is an index place, and no user collection has yet asked for
more.

Decoding validates the image because a malformed image could break the domain's own operations; it
leaves handles alone because access already checks them. Goose's `from_bytes` pass
([Goose](https://github.com/aardappel/goose/blob/master/docs/goose_spec.md)) is the right design for
references that are dereferenced unchecked, which these are not. Vale's successor dropped
generational references to arbitrary objects in 2026
([Valen](https://verdagon.dev/blog/golden-spike-reviving-vale-valen)); that concerns references into
any object, not handles into one owned domain, and is no evidence either way here. Hylo's subscripts
([language tour](https://docs.hylo-lang.org/language-tour/subscripts)) are the strongest form of a
yielded place, and their cost is a new declaration with its own yield rule. Any novelty claim about
handle meaning across copy-on-write copies waits for G-123's search.

## Revisit if

- A decoded handle naming a generation the domain has not issued yet later resolves, once the domain
  issues it, and a program loses data that way. That is evidence for checking on decode that every
  handle inside a domain's own payloads names a generation at or below its slot's, recorded with the
  values it would then refuse.
- A crucible program answers wrongly because of untagged domains sharing coordinates or because of
  two-sided divergence, in a way tags and payload types cannot reasonably prevent.
- A first-party library written in Wizzy needs in-place update through an abstraction it cannot expose
  as a field path. That is the trigger for a place-yielding declaration, with what it does to
  `insert_if_absent` stated.
- The cursor drain cannot keep `max_deferred_batch` within the bound on some backend.
- A measurement shows canonical allocation's O(log v) dominating a real program, which under
  [ADR-0176](0176-performance-numbers-are-information-not-doors.md) is information for a record that
  weighs it against canonical equality.

**Amended 2026-11-16 by [ADR-0213](0213-ten-corrections-close-the-m3-records-audit.md).** Three changes.

- Item 15 declares two more sentences of ADR-0131. Its Acceptance's "a persistence round-trip that remaps handles explicitly" becomes "a persistence round trip preserves coordinates, and merging a loaded domain into a live one remaps handles explicitly", as G-096's line and item 11 read. The `Graph` bullet's "typed node and edge handles, adjacency in both directions, and traversal that does not recurse on the host stack", which the bullet quoted above leaves out, becomes: its node and link handles are typed and its adjacency runs both ways (`outgoing`, `incoming`); every operation is iterative, and traversal is user code over an explicit `List` or `Deque` (ADR-0178 item 5), so no traversal helper exists.
- Item 14's first bullet becomes: `g.add_node(v) -> Handle<N>`; `g.remove_node(n) -> (N, List<E>)?` removes `n` and every incident link and moves their payloads out, the links in ascending link-slot order, for every `E`, and answers `None` for a stale node. The `E: Copy` bound and "a graph with linear link payloads disconnects them first" go: the bound is static, so disconnecting every link never let the call check, and no other operation removes a node.
- Item 12's first bullet becomes: a domain crosses a task boundary as a value exactly when it is `Transfer`, copied when it is `Copy` and moved when it is linear ([ADR-0132](0132-a-resource-may-move-between-tasks-atomically.md)). `Arena<Secret>` is `Copy` and `Transfer` and not `Data`, like `Secret`, and the bullet as accepted, which named only the `Data` copy and the linear move, restated a gap of [spec chapter 11](../spec/11-concurrency.md#crossing-between-tasks). ADR-0213 owns closing it, and chapter 11 now says such a value crosses by copy.

**Amended 2026-12-05 by the integrator's decision at G-096.** Item 11 is met through plain data instead of direct encodings: `std.json` never sees a domain's representation. `a.snapshot()` and `g.snapshot()` answer the public prelude records `ArenaSnapshot<T>` (`tag`, `slots`), `SlotSnapshot<T>` (`generation`, `value`), `GraphSnapshot<N, E>` (`tag`, `nodes`, `links`) and `LinkSnapshot<E>` (`generation`, `value`, and a live link's `source` and `target` node slots), whose encodings `std.json` writes as a derived struct's; `restore()` validates every rule item 11 lists and answers `Err` with the path. A slot's absent value is written `null`, and a handle has no plain form yet.
