# Design: Resource Types vs. Uniqueness Inference

Decision: [ADR-0015 §resources](../decisions/0015-object-model.md), refined by
[ADR-0025](../decisions/0025-resource-cleanup.md). **Shipped in v0.2** — the normative
surface is [spec/12](../spec/12-resources.md).

Wizzy has two systems that reason about uniqueness. The original draft brief never said
where one ends and the other begins; that boundary is the entire content of this design:

> **`resource` is a semantic contract. Uniqueness inference is an invisible
> optimization. The first may produce compile errors; the second never may.**

## `resource` types — the contract

Some values *are* inherently unique in the world: a file handle, a socket, a database
transaction, a lock, a GPU buffer, a non-duplicable capability. Declaring a type
`resource` makes linearity part of its **public API**:

```wzi
resource FileHandle {
    // fields...
}

fn process(input: FileHandle) { ... }     // takes ownership

let f = try open("data.txt")
process(f)                 // ownership moves into process
f.read_line()              // COMPILE ERROR: f was moved
                           //   note: moved into `process` on the previous line
```

Guarantees:

- **Non-copyable**: assignment and argument passing *move*; use-after-move is a compile
  error with a note pointing at the move.
- **Must be consumed**: every path through a scope either moves the resource onward or
  reaches its `close`/consuming method; forgetting one is a compile error (not a silent
  finalizer).
- **Deterministic cleanup**: `return`, a failing `try`, `break` and `continue` close what
  they leave behind, in reverse declaration order — newest first. Falling off the end of
  a scope with one still live is the compile error above, because there the compiler
  cannot know whether you meant `commit` or `rollback`
  ([ADR-0025](../decisions/0025-resource-cleanup.md)).
- **Panic behavior**: if a panic unwinds a scope owning live resources, their cleanup
  runs in reverse declaration order before the abort completes. **Not implemented in
  v0.2**: the other four exits are program points the compiler can name, a panic is not,
  and running guest code while the machine unwinds needs the re-entrant teardown the
  memory engine's drop machinery introduces. It lands with that milestone.
- `inout` borrowing of a resource is allowed (`fn read_line(f: inout FileHandle)`) — use
  without consuming, exclusivity enforced like any `inout`.

The keyword is deliberately *rare*: ordinary data (structs, lists, strings) never needs
ownership reasoning. If a type doesn't represent something the outside world holds
uniquely, it isn't a `resource`.

Two rules fell out of building it, both in [spec/12](../spec/12-resources.md): every
resource type needs exactly one `fn close(r: T)` in its own module — that is what an
abandoning path calls, and there is no sensible default — and a resource may live only as
a binding, a parameter, a return, a field of another resource, or the payload of an
`Option`/`Result`. Anywhere else it would be copied, dropped or compared as if it were
data. It also has none of the five derived traits, for the same reason.

## Uniqueness inference — the optimization

Separately, the compiler's borrow/uniqueness analysis
([memory.md](memory.md)) proves ordinary values uniquely referenced to reuse their
storage and skip copies. Rules of engagement:

- It never changes observable behavior.
- It never produces an error or warning.
- It never leaks into signatures, docs, or diagnostics — except through *opt-in*
  transparency: `wzi explain-memory` shows its decisions
  ("`buffer` reused in place; `user` stack-allocated; no counting on this path").

A programmer can write Wizzy for years without knowing this layer exists. That asymmetry
— contract visible, optimization invisible — is the design.
