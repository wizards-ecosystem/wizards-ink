---
title: Standard library
description: The small current prelude and host-boundary module ring.
sidebar:
  order: 4
---

The current standard ring is intentionally small:

| Module       | Current role                                         | Authority family      |
| ------------ | ---------------------------------------------------- | --------------------- |
| `std.io`     | Standard output and error primitives                 | `io`                  |
| `std.fs`     | File reads, writes, existence, and directory listing | `fs.read`, `fs.write` |
| `std.env`    | Program arguments and environment access             | `env`                 |
| `std.time`   | Clock and sleeping primitives                        | `time`                |
| `std.random` | Runtime random draws, seedable by the runner         | `random`              |

Collections, options, results, strings, numeric operations, channels, and common helpers
are available through the prelude and compiler primitive inventory. `map`, `filter`, and
`sort_by_key` are ordinary generic Wizzy functions in the compiled prelude.

There are no standard-library resource handles, networking module, HTTP stack, package
APIs, or outer library ring today. The generated
[prelude inventory](../spec/prelude-inventory/) is the source-bound detailed reference.
