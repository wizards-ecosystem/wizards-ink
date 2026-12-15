# ADR-0238: A None struct field is left out of derived JSON

- Status: accepted
- Date: 2026-12-12
- Amends: [ADR-0159](0159-json-preserves-optional-states.md) (`None` is `null` only where no key
  holds it), [ADR-0027](0027-serialization.md) (`Option` at a key is the value or nothing)

## Problem

Derived JSON wrote a struct field that is `None` as `"key": null`. Every protocol the language's
own tools speak, the Language Server Protocol, the Model Context Protocol and JSON-RPC, leaves an
absent member out, so the first-party tools built every answer by hand as `json.Value` instead of
declaring the answer as a typed struct.

## Program

- [a_none_member_is_left_out_and_reads_back_from_an_absent_key_or_null.wzi](../../crates/wizc/tests/programs/json/a_none_member_is_left_out_and_reads_back_from_an_absent_key_or_null.wzi):
  every derived value reads back as itself, with `None` at a key, in a list, in a map, in a
  positional payload and as the whole document.
- [compiler/src/tool_mcp.wzi](../../compiler/src/tool_mcp.wzi): the MCP `initialize` answer is a
  typed struct with derived JSON, byte-identical to the hand-built one it replaced.

## Decision

A struct field or a labeled payload that is `None` is left out on write; on read an absent key
and an explicit `null` both give `None`. A `None` that no key holds, an element of a list, a map
entry's value, a positional payload or a whole document, is still `null`, and an optional layer
whose payload can write `null` is still `{"Some": value}`. There is one encoding per type, no
setting and no per-field attribute.

## Rejected

- Keep `null` for a `None` field: every protocol answer stays a hand-built `json.Value`.
- A per-field attribute, as serde's `skip_serializing_if`: a writer would choose between two
  encodings of one type, and the attribute would be written on nearly every optional field.
- Leave out a `None` map entry too: a map's key is data, and dropping it changes the map that
  reads back.

## Interactions

- Memory, effects, authority, concurrency: none.
- Tooling: a typed answer struct replaces a hand-built `json.Value`.
- Native and component boundaries: none.
- Self-hosting: the rule lives in `std.json`'s writer, which both compilers' derived codecs call;
  neither generator changes for it.

## Migration status

Experimental. No shipped document format exists; a reader of the old encoding reads the new one,
since `null` still reads as `None`.

## Acceptance

The corpus program above, run by the recorded-behaviour test, and the MCP sessions in
`compiler/frontends.json`.

## Rationale

Protocol Buffers' JSON mapping treats an absent and a `null` member alike as unset, Go's
`omitempty` leaves an empty field out, and serde's `skip_serializing_if = "Option::is_none"` is
the form nearly every protocol crate writes. Making that the one encoding gives Wizzy the
protocols' shape without a setting, and reading both forms keeps every older document readable.

## Revisit if

A real protocol requires an explicit `null` member that a `json.Value` field cannot express.
