# Wizzy v0.1 Spec — 9. Modules, Projects, and Testing

## Project layout

```text
my-project/
├── wzi.toml
├── src/
│   ├── main.wzi           // entry module: has fn main() uses io
│   └── geometry.wzi       // project module `geometry`
└── tests/
    └── geometry_test.wzi  // extra test modules (also runnable: any file's test blocks)
```

`wzi.toml`:

```toml
[package]
name = "my-project"
version = "0.1.0"

[dependencies]
# third-party packages, post-v0.1: http = "1.2"
```

## Modules and imports

Every file under `src/` is a module named by its filename. Imports:

```wzi
import std.fs as fs                 // standard library — always std-qualified
import std.env as environment
import geometry as shapes          // project-local module (src/geometry.wzi)
```

- The **standard library is always `std.`-namespaced** (`std.fs`, `std.http`, …); bare
  names are project modules or (later) third-party packages. No ambiguity, no shadowing
  of std by dependencies.
- Every import explicitly names its binding after `as`: the path chooses the module and
  the binding is the qualifier used in this file. After `import std.env as environment`,
  use `environment.args()`.
- A bare import is `missing-import-alias` with a machine-applicable insertion of the last
  path segment. There are no glob or selective imports.

## Visibility and module-level constants

Items are module-private by default; `pub` exports:

```wzi no-parse
pub struct Point { x: Float, y: Float }

pub fn area(p: Polygon) -> Float { ... }

fn helper() { ... }        // private to this module
```

A `pub` item's **signature may not name a private type** — `private-in-public`. A public
function's parameters and return, a public struct's fields, a public enum's payloads, and
an annotated public constant's type are all part of what the module exports, so a private
type in one of them is exported too: the importing module is refused the name `Closed`
and can still hold one, and read every field of it. Privacy that a single public function
undoes is not privacy. Either mark the type `pub`, or keep the item off the module's
surface — and the author hears about it at the signature, which is where the decision was
made, rather than at somebody else's use.

Constants are **top-level `let`** ([ADR-0021](../decisions/0021-calls-and-constants.md))
— restricted to compile-time-evaluable expressions, so no initialization order exists;
naming is `snake_case`, like every value binding
([ADR-0074](../decisions/0074-top-level-let-uses-value-case.md)). Top-level `var` does not exist:
global mutable state is impossible.

```wzi
let max_retries = 3
pub let default_port = 443
let origin = Point(x: 0.0, y: 0.0)

let t = now()      // error: top-level let must be compile-time evaluable
```

## v0.1 standard library inventory

Small on purpose. Available without import (prelude): `Option`, `Result`, `Some`, `None`,
`Ok`, `Err`, `List`, `Map`, `print`, `panic`, `sqrt`, `abs`, `min`, `max`, `Float()`,
`Int()`.

Some of the prelude is **written in Wizzy** rather than built into the compiler —
`map` and `filter` are ordinary generic functions, which is why a callback they take may
block ([chapter 11](11-concurrency.md)) and why their effects are inferred rather than
declared. Nothing marks a prelude function as special: it is in scope everywhere and
dot-callable like any other function whose first parameter fits.

| Module | Contents | Declares |
| --- | --- | --- |
| `std.fs` | `read_text(path) -> Result<String, fs.Error>`, `write_text(path, text) -> Result<(), fs.Error>`, `exists(path) -> Bool` | `fs.read`, `fs.write` |
| `std.env` | `args() -> List<String>`, `var(name) -> String?` | `env` |
| `std.io` | `read_line() -> String?` (stdin) | `io` |
| `std.time` | `now_ms() -> Int`, `sleep_ms(ms)` | `time` |
| `std.random` | `int(low, high) -> Int`, `float() -> Float` | `random` |

`print` is in the prelude and carries `io`. Each module *declares* the effect namespace
its primitives carry — the compiler has no built-in effect list
([chapter 5](05-functions.md)).

`std.http`, `std.json`, `std.net`, `std.process` are later — their sketches live in
[examples/future/](../../examples/future/), and each arrives together with its effect
namespace.

## Testing

Test blocks are first-class declarations, allowed in any module:

```wzi
test "distance is symmetric" {
    let a = Point(x: 0.0, y: 0.0)
    let b = Point(x: 3.0, y: 4.0)
    assert distance(a, b) == distance(b, a)
}
```

`wzi test` compiles every module (including `tests/`), runs every test block, and reports
structured results. `wzi run` ignores test blocks. Convention: unit tests live next to
the code; cross-module tests live in `tests/`.
