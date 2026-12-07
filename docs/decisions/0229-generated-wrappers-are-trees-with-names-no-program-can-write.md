# ADR-0229: Generated wrappers are trees with names no program can write

- Status: accepted
- Date: 2026-11-29
- Amends: [ADR-0214](0214-wir-m-has-one-image-and-the-substrate-reads-it-through-the-verifier.md)
  (image format version 4), [ADR-0195](0195-a-native-binding-is-a-contract-called-through-a-closed-shape-table.md) and
  [ADR-0196](0196-a-component-is-instantiated-with-wizzy-callables-and-nothing-else.md) (how the
  wrappers of a `binding` and a `component` are made), and the JSON codecs derived for a module that
  imports `std.json` ([ADR-0161](0161-json-encodings-are-derived-where-std-json-is-imported.md))

## Problem

The compiler makes Wizzy items no one wrote: the wrappers of each `binding` and `component`
declaration, and the JSON codec of each struct and enum of a module that imports `std.json`. Made as
source text and read back, a wrapper is only as sound as the words spliced into it. A word that is no
name reaches the parser; a parameter can take the name the body uses for a local, the twin module
or `from_code`:

```wzi
binding sim from "libsim.so" {
    twin sim_twin
    fn step(sim_twin: Int) -> Int
}
```

Here the wrapper's `sim_twin.step(sim_twin)` would call through the parameter, not the module. The
text also needs a diagnostic for text that does not read back, and a position mapping from the
region it is read in to the declaration it came from.

## Decision

**A generated item is built as syntax tree nodes, never as text.** Both compilers build the
wrappers and codecs as nodes of the module they belong to. No generated text is lexed or parsed,
and no region follows the module's text.

**A name the generator binds has a spelling no lexer accepts.** It is `#`, a role word and an
ordinal: `#raw1`, `#handle2`. One count runs through each generated function, from 1, in the order
the names are bound: the parameters left to right, then the body in reading order. No program can
write such a name, so none can capture it or be captured by it, and resolution treats it as any
other local. The role words are `argument`, `handle`, `id`, `raw`, `region`, `result`, `status`,
`simulated`, `fields`, `tagged`, `items` and `payload`.

**A parameter a call can label keeps its spelling.** A plain-name parameter is labeled with its own
name at the caller's choice ([chapter 5](../spec/05-functions.md#argument-labels-and-defaults),
[ADR-0021](0021-calls-and-constants.md), [ADR-0072](0072-parameter-patterns-without-names-are-positional.md)),
so a wrapper's parameters are part of what a call writes:

- a binding function's receiver is `_binding`, a component function's is `instance`, and
  `instantiate`'s is `_component`;
- a generated `close` takes `owner`, or `instance` for a component's instance;
- a codec's functions take `value` and `out`, `document` and `at`, and `at`, as `json.Json`
  declares them;
- each member parameter written with a plain name keeps that name, and one written as a pattern is
  positional, so it is bound as `#argument` with its ordinal.

A member parameter, or a component import, spelled like the receiver it would sit beside is refused
at contract read with `foreign-word` on that parameter, since two parameters of one function cannot
share a label.

**A name the generator refers to and does not bind is resolved in the module's scope.** The twin
module, `from_code` and the module before it, the declared types and their constructors are
references no local can shadow. The prelude's variants and the boundary primitives resolve in the
prelude alone, so no local and no module item can stand for them: a module may declare its own
`native_twin` or `Some`, and the wrappers still reach the primitive and the variant. A program cannot
write such a reference.

**A generated node is placed at its origin and marked as generated.** Its span is the name of the
member that caused it, or the declaration's name when no member did, so a diagnostic in a wrapper is
reported there. Everything that maps a position to a node (hover, definition, references, rename,
formatting, the outline) tells generated nodes apart by the mark, never by their span.

**The dumps print generated names as spelled here and nothing that depends on a text region.** The
outline lists written items only. The declaration dump lists generated items as declarations, with
these spellings, and a diagnostic inside one at its origin.

`foreign-word`, `reserved-word` and `reserved-type-name` stay for the words a contract turns into
items a program sees: the declaration's name and its type, each member, resource, holder type and
the twin. No diagnostic exists for generated text.

## Consequences

- Every spelling a user can write is safe in every member parameter; the capture cases are
  programs that compute the right value.
- A diagnostic, panic or effect report from a wrapper is shown at the member or declaration that
  caused it, by the node's own span.
- A signature shows `#argument` and an ordinal only for a parameter written as a pattern.
- The image no longer carries a table from generated text to declarations: a module's location is
  its path and source, and the format version is 4. No bootstrap hop is recorded for it
  ([ADR-0225](0225-the-fixed-point-is-held-with-the-checks-it-cannot-replace-and-the-frozen-seed-keeps-running.md)
  item 6): no image built by the Wizzy compiler exists yet.
