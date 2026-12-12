# ADR-0216: An aggregate is one block and a list of scalars is flat, in one layout both engines share

- Status: accepted
- Date: 2026-11-21
- Amended by: [ADR-0236](0236-native-code-holds-machine-values-and-runs-each-task-on-its-own-stack.md) (native code has its own typed layout; the agreement law no longer binds it)
- Amends: [ADR-0107](0107-native-optimization-follows-pointwise-proofs-and-ownership.md) (the
  native tree arena, its field pool and its invisible reuse are gone: native code builds, reads and
  releases the same counted blocks as the VM), [ADR-0086](0086-native-execution-holds-the-performance-gate.md)
  (its counter agreement is stated as two laws, checked over the whole corpus)
- Closes: the roadmap decision points "Whether values whose lifetimes nest lexically leave
  reference counting for compiler-assigned bump regions" (neither) and "How far value layout goes
  past one block per aggregate" (one block, no further), informed by experiment E-7

## Problem

A value had two layouts, one per engine, joined by copies. On the VM a struct, an enum value or a
tuple was a counted node holding a `Vec<Value>` header, with the fields in a second allocation the
guest counters never saw, and a `List<Int>` was a vector of 32-byte tagged values. The native tier
kept its own forms: an append-only tree arena of 8-byte untagged fields for structs and enums
whose fields are scalars or other trees, a packed chain for one-field wrappers, an `Rc<Vec<i64>>`
beside every integer list, and an optional-integer form. Every value crossing between the forms
was copied (`import_value`, `import_tree`, `into_value`), and when guest counting was switched on
the native tier stopped using its forms altogether, so a counted run never executed what an
uncounted run executes and no counter could measure a layout. G-108 asks for one layout: an
aggregate's fields in one block, a list of copyable values flat, on both engines. Two roadmap
decision points wait on its record: whether lexically nested lifetimes leave reference counting
for compiler-assigned regions, and how far the layout goes past one block per aggregate.

## Program

Three accepted programs show the layouts, before and after. Sizes are for a 64-bit host; a `Value`
is 32 bytes (a one-byte kind, padding, and a 24-byte payload, asserted in `interp/value.rs`).

[examples/v0.1/structs.wzi](../../examples/v0.1/structs.wzi) builds `Point(x: 0.0, y: 0.0)`.

| | VM | Native tier |
| --- | --- | --- |
| Before | a 64-byte node (count word, type tag, drain and reset pointers, `Vec` header) and a separate 64-byte field buffer: two allocations, one counted | 16 bytes in the state's tree arena, freed only when the arena is cleared; a copy to the VM rebuilds the node and buffer |
| After | one 88-byte block: a 24-byte header and two fields; one allocation | the same block, read and written in place |

[benchmarks/memory/alloc_churn.wzi](../../benchmarks/memory/alloc_churn.wzi) builds 1,023
`Some(Node(value:, left:, right:))` and 1,024 `None` per round, 200 rounds.

| | VM | Native tier |
| --- | --- | --- |
| Before | per tree node four allocations: the `Some` node and buffer, the `Node` node and buffer, 256 bytes; a `None` is a 64-byte node | 24 bytes of arena per tree node (the wrapper shares its child's fields) and none for `None`, with no count, reclaimed only at a resident resume point; the arena reached 3.9 MB before its one reclaim (E-7) |
| After | two blocks, `Some` (56 bytes) and `Node` (120 bytes): 176 bytes in two allocations; every `None` is the process's one `None` block, with no allocation | the same blocks, counted, returned to the frame's reuse pool when released |

[benchmarks/memory/cow_unique.wzi](../../benchmarks/memory/cow_unique.wzi) pushes 4,096 `Int`s and
writes them 500,000 times; [generated/problems/word_break.wzi](../../generated/problems/word_break.wzi)
keeps a `List<Bool>` table.

| | VM | Native tier |
| --- | --- | --- |
| Before | `List<Int>`: 4,096 32-byte values, 128 KiB; `List<Bool>`: 32 bytes per element | a second, flat `Rc<Vec<i64>>` beside the guest storage, copied back into tagged values whenever the VM reads the list; `List<Bool>` stays on the VM |
| After | `List<Int>`: one buffer of 4,096 8-byte words, 32 KiB; `List<Bool>`: one byte per element | the VM's own buffer, read and written through a pointer to it |

## Decision

**A struct value, an enum value and a tuple are each one counted block, and a list whose elements
are scalars of one kind stores them flat at their own width; both engines read and write this one
layout, and no other form of these values exists.** A block is a 24-byte header followed by its
fields inline. The header holds the count word that every counted node has (the count, the bit
that marks atomic promotion, the two bits of [ADR-0209](0209-observable-cleanup-is-lexical.md)'s
cached "reaches a channel" answer, and the immortal sentinel), the struct or enum identity, the
variant, and the field count. The fields are `Value`s, whose layout is fixed (`#[repr(C, u8)]`: a
one-byte kind at offset 0 and the payload at offset 8), so compiled code reads a field's kind and
payload at fixed offsets. An enum value's block is the size of its variant's payload: `Some(x)` has one
field, and a variant with no fields is one immortal header per process, like a literal string,
which no count operation touches, so `None` costs no allocation. Whether a block is a struct, an enum value or a tuple is the
`Value` kind that points at it, so destructuring a struct into a tuple keeps its block. A block's
drain pushes its fields onto the release worklist in field order, and a released block is reused,
within its frame, only for a block of the same field count. A list's storage is one counted
buffer of `Value`s, or of one scalar kind at its width: 1 byte for `Bool`, `I8` and `U8`, 2 for
`I16` and `U16`, 4 for `I32`, `U32` and `F32`, 8 for `Int`, `Float`, `U64` and `F64`, 16 for `I128`
and `U128`. A list takes the flat form of the first element it receives, so an empty list has no
element form until its first push; a write of a value of another kind turns the list general,
which typing makes impossible except for a list whose elements are not scalars. A slice is a
window over either storage, and copy-on-write, in-place reuse and the separation counters work on
both. Text, maps, sets, deques, heaps, `Bytes`, closures, tasks, channels and faults keep their
counted nodes unchanged; a resource is a struct and is therefore a block. Native code holds a
block as a pointer to it in a register and a list through a pointer to its buffer, retains and
releases at exactly the WIR-M operations the VM executes (inline, handing a last release to the
runtime, which drains the block as the VM would), and allocates through the same frame pools, so
a counted native run executes the same code and layout as an uncounted one and counting only
records events. Two
counter laws hold on both engines for every program: **balance**, a finished run's allocations
equal its logical frees and every release beyond a node's last answers a retain; and
**agreement**, the native tier's allocations, logical frees, copy-on-write clones, crossings and
releases beyond retains equal the VM's, because every operation either runs on the VM or runs
natively with the VM's count effects. Retain and release pairs are not compared one by one: an
engine that lends a value where the other copies it, or copies where the other lends, adds or
removes a pair that no program can observe, as ADR-0209's as-if rule allows. A native lowering
that removes a node the VM builds, a construction whose only use is a projection or a compact task
record, records the allocation and free it stands for. The counters of literal roots, frame pools
and the deferred queue describe the process and its representation and are not compared. A native lowering that removes an
allocation, such as a construction whose only use is a projection, records the allocation and the
free it removed. No values leave reference counting for compiler-assigned regions, and the layout
goes no further than one block per aggregate: no variable-size payload is stored inline.

## Rejected

- **Compiler-assigned bump regions for values whose lifetimes nest lexically.** E-7 built two
  candidates behind an engine-only switch: arena marks reset at scalar returns and loop back edges
  from an escape summary over WIR-M, and stack slots for constructions used only by projection.
  Neither needed an annotation, rejected a program, or changed output, panic text or cleanup order
  across the corpus and a 74-program population, with all 296 runs agreeing with the VM. The stack
  candidate found no site, because the one pattern it admits is already allocation-free. The arena
  candidate cut alloc_churn's arena from 4.3 MB to 0.12 MB and changed nothing else measurable,
  because native code builds trees only in direct bodies. One program is too thin to change the
  memory model, and its counted runs over-counted allocations in five tree programs for a reason
  never found. With the arena gone the question is closed at "neither".
- **Variable-size inline payloads, as in Goose,** where nested text and lists sit inside their
  parent with no pointer. Copying such a value costs its size, which breaks the O(1) assignment
  and O(1) slicing [memory.md](../design/memory.md#cost-model) specifies for every engine.
- **Keeping the native arena as a second form behind the shared one.** It is the copying
  boundary this record removes, and its uncounted handles are why a counted run had to switch it
  off. The arena's 8-byte fields and bump allocation cost less per node than a counted block; that
  is the price of one layout, and it is reported, not hidden.
- **Lean-style typed fields** ([Lean 4](https://github.com/leanprover/lean4/blob/master/src/include/lean/lean.h)'s
  `lean_ctor_object`: one header with the object fields first, a scan count, then unboxed scalar
  fields; Koka's C backend is the same shape). The VM runs erased generic code, so a field's static
  type is not known where it is read, and every VM path that borrows a field as a `Value` would
  need the shape. Scalar fields at their width and a scan count pay when types are concrete, which
  is the monomorphized lowering of G-109's N3, and the block's header leaves room for a scan count.
- **Niche filling, as in Rust's `Option<Box<T>>`.** A null pointer for `None` and the child's own
  pointer for `Some` would remove alloc_churn's wrapper block, but an erased `T` may itself be an
  option, so the VM cannot tell `Some(None)` from `None` without the type. It needs concrete types,
  as typed fields do.
- **A one-word uniform representation, as in OCaml,** with tagged 63-bit integers and everything
  else boxed. It halves a field, but a list window, `Bytes` window and wide integer are three words
  today and would each become a box, so slicing would allocate. OCaml's own exception, unboxed
  float arrays, is what the flat list keeps.
- **Flat lists of copyable aggregates** (`List<Point>` as one array of inline points, as Lobster
  stores its value structs inline in vectors and Roc and Swift store any concrete element type). An
  element's size is not known to the erased VM; it belongs with typed fields.

## Interactions

- **Memory:** a struct, enum value or tuple costs one allocation instead of two, and its header is
  24 bytes instead of 64. A flat list's element is its width instead of 32 bytes. On the native
  tier a tree node is now a counted block from the frame pool instead of arena words, so native tree
  programs use more memory and allocator time than before; the comparison reports how much. The
  cost model's semantic column is unchanged; its optimization column names the layouts.
- **Effects:** none.
- **Authority:** none.
- **Concurrency:** a crossing moves or shares a block or a list buffer by its count, exactly as it
  did a node. Native tasks are unchanged.
- **Tooling:** `wzi explain-memory` names the layout of every struct and enum the program declares,
  per variant, and of every list it builds whose elements are scalars. The runtime counters keep
  their meaning; the native tree counters (`tree_copies`, `tree_copied_fields`, `tree_arena_resets`,
  `tree_reclaimed_fields`) are gone with the arena.
- **Native and component boundaries:** the native tier reads blocks and list buffers in place, so
  no value is imported or exported at a native boundary. The native integer map keeps its own
  entry table beside the guest map; maps are outside this record. Foreign and component values
  convert at their boundary as before.
- **Self-hosting:** the self-hosted compiler's own aggregates and tables get this layout with no
  change to its source. The layout is the runtime's, not part of the WIR-M image.

## Migration status

Pre-baseline under [ADR-0126](0126-stability-is-earned-in-stages.md). No program changes meaning,
output, panic text or cleanup order. Allocation counts change: on the VM every struct, enum value
and tuple loses its uncounted buffer, and native counted runs now count what the VM counts.

## Acceptance

`cargo test -p wizc --test corpus`: every run program agrees on both engines in output, panic text
and cleanup order, and in the logical counters of the agreement law, with both runs balanced. The
memory and runtime benchmark comparison on the reference machine, before and after, is reported
with the change under [ADR-0176](0176-performance-numbers-are-information-not-doors.md).

## Rationale

The layout is the one the language's semantics already implies. Reference counting with reuse,
which [ADR-0010](0010-memory-optimized-rc.md) chose, needs one count per value that answers
uniqueness; an uncounted arena cannot answer it, which is why the native tier had to leave its
arena whenever the VM or a counter looked. Lean 4 and Koka put the header and fields of a
constructor in one allocation for the same reason, and Swift stores a class's properties inline
after its header. A fixed `Value` layout lets compiled code read a field without a helper, as
Swift's existential containers give generic code a fixed-size inline buffer it can address. The
flat list is OCaml's unboxed float array and Roc's list of scalars: scalars are where
the 32-byte tag costs most and where the native tier already wanted a flat buffer. Each layout the
record declines (typed fields, niches, flat lists of aggregates) needs a value's concrete type,
which only the monomorphized lowering has, so declining them now leaves that lowering free to add
them without a second representation.

E-7's evidence for regions is thin, and the record says so: one program in 74 changed, the stack
candidate had no site, and the arena candidate had an unexplained over-count. "Neither" rests on
that absence of population, not on a measured loss.

## Revisit if

- The monomorphized lowering (G-109's N3) gives values concrete types: typed fields with a scan
  count, niche filling for options of aggregates, and flat lists of copyable aggregates are then
  candidates, each measured against this layout.
- A profile of the self-hosted compiler, or a benchmark family that builds trees per iteration in
  ordinary bodies (an interpreter's syntax tree per expression, a parser's tokens per line), shows
  allocation or release of blocks as a dominant cost; that reopens regions, with E-7's arena
  candidate as the starting point.
