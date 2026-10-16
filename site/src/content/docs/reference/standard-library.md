---
title: Standard library
description: The prelude, the five host modules and the effect each one carries, and what the library does not contain yet.
sidebar:
  order: 4
---

The standard library today is a prelude plus five host modules. The prelude is available
without an import: collections (`List`, `Map`, `Set`, `Deque`, `Heap`), `Option` and
`Result`, strings, numeric operations, ranges, channels, and the common helpers. The
numeric operations cover `Int`, `Float`, the fixed-width integers `Int8` to `Int128` and
`Uint8` to `Uint128`, and the raw floats `Float32` and `Float64`: a conversion named after
each type, such as `Uint8(n)`, with its `checked_` partner, the `checked_`, `wrapping_`,
and `saturating_` arithmetic families, and `to_bits`, `from_bits`, and `total_key` for raw
floats. `map`,
`filter`, and `sort_by_key` are ordinary Wizzy functions in the prelude, so a callback
passed to them may suspend like any other code.

The host modules are imported with `import std.<module>`, which binds `<module>`, or
`import std.<module> as <name>` to bind another name. Each declares the
effect its operations carry, which is what appears in a `uses` clause and in the
`wzi capabilities` report:

| Module       | What it provides                                     | Effect                |
| ------------ | ---------------------------------------------------- | --------------------- |
| `std.io`     | Standard output and standard error                   | `io`                  |
| `std.fs`     | File reads, writes, existence, and directory listing | `fs.read`, `fs.write` |
| `std.env`    | Program arguments and environment variables          | `env`                 |
| `std.time`   | The clock and sleeping                               | `time`                |
| `std.random` | Seedable random draws, replayable by the runner      | `random`              |

The exact signature of every prelude function and module operation, with its effect and
behavior facts, is in the generated [prelude inventory](../spec/prelude-inventory/),
which a test keeps equal to the compiler's own tables.

Not in the library today: resource types such as file handles (`fs.read_text` opens and
closes in one call), networking, HTTP, JSON, process control, package APIs, and a secure
random source. Each arrives with its effect namespace at the milestone named on the
[roadmap](../../project/roadmap/).
