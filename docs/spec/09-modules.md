# Wizzy v0.1 Spec, 9. Modules, Projects, and Testing

This chapter defines project layout, modules and imports, visibility and constants, the
standard surface and entry signatures, and test blocks.

Decisions: [ADR-0052](../decisions/0052-imports-name-their-binding.md),
[ADR-0136](../decisions/0136-six-ergonomic-changes-close-the-syntax-faucet.md),
[ADR-0075](../decisions/0075-naming-grammar-and-semantic-renames.md),
[ADR-0081](../decisions/0081-opaque-types-seal-construction.md),
[ADR-0093](../decisions/0093-an-import-may-name-a-type.md),
[ADR-0102](../decisions/0102-editor-buffers-are-program-inputs.md),
[ADR-0105](../decisions/0105-entry-errors-are-host-outcomes.md), and
[ADR-0159](../decisions/0159-json-preserves-optional-states.md).

## Project layout

```text
my_project/
├── src/
│   ├── main.wzi           // entry module: has fn main() uses io
│   └── geometry.wzi       // project module `geometry`
└── tests/
    └── geometry_test.wzi  // extra test modules (also runnable: any file's test blocks)
```

A project may have a `wzi.toml` beside `src/`, which makes it a package that can depend on others
([chapter 14](14-packages.md)). `wzi new` writes one. A project without it is a single package
with no dependencies and loads as it always has, read at the toolchain's current language level.

`src/` and `tests/` share one project-module namespace. Two `.wzi` files with the same
filename stem are `duplicate-module`, including when one test file is loaded directly;
the loader never chooses one by directory search order. A module filename must have a
valid Unicode stem, and unreadable project directories or entries are host load errors.

## Modules and imports

Every file under `src/` is a module named by its filename. Imports:

```wzi
import std.fs                       // standard library, always std-qualified; binds fs
import std.env as environment       // binds environment
import geometry as shapes           // project-local module (src/geometry.wzi)
import geometry.Shape               // a pub type inside that module; binds Shape
```

- The **standard library is always `std.`-namespaced** (`std.fs`, `std.http`, …); bare
  names are modules of this package, and `import <dependency>.<module>` names a module of a
  package `wzi.toml` declares ([chapter 14](14-packages.md#the-package-graph)). No ambiguity, no shadowing
  of std by dependencies.
- An import binds one name: the one after `as` when it is written, and otherwise the
  last segment of its path
  ([ADR-0136](../decisions/0136-six-ergonomic-changes-close-the-syntax-faucet.md)). The
  path chooses the module and the binding is the qualifier used in this file: after
  `import std.fs`, use `fs.read_text(path)`; after `import std.env as environment`, use
  `environment.args()`. `as` is for a different name. An `as` that repeats the last
  segment, as in `import std.fs as fs`, is the warning `redundant-import-alias`, and
  `wzi fix` removes it.
- **Two imports binding one name, or an import binding a name the module declares, is an
  error, never a silent shadow**, whether the bindings are written or implicit:
  `import std.io` beside `import net.io` is `duplicate-import`, and `import geometry` in a
  file that declares `fn geometry()` is `import-name-taken`. Give one of them its own
  name with `as`.
- **A path may end at a `pub` type instead of a module**
  ([ADR-0093](../decisions/0093-an-import-may-name-a-type.md)), and the binding is then a
  type name in this file. `Shape` is writable wherever a type is, `Shape(...)` constructs
  it, and **an imported enum's variants become bare candidates exactly as a local enum's
  are** ([chapter 6](06-pattern-matching.md)):

  ```wzi
  import lexer.TokenKind

  fn describe(kind: TokenKind) -> String {
      match kind {
          Plus => "plus"
          Minus => "minus"
      }
  }
  ```

  Every rule around bare variants is unchanged. Two in-scope enums sharing a variant name
  is `error[ambiguous-variant]` naming both qualified spellings, an opaque type's variants
  stay unconstructible outside their module, and a new import can turn a bare use into an
  error but never into a different program. The module form still works, so
  `lexer.TokenKind.Plus` needs no type import.
- A path may end at a `pub` interface the same way, `import shapes.Describe`, and the
  binding then names the interface in this file's bounds and conformances
  ([chapter 10](10-traits.md#interfaces)). An interface and a type share a module's names,
  so one binding cannot be both, and the binding is never a derived trait's name or `Data`
  (`reserved-interface-name`), so `T: Ord` means the trait in every file.
- A binding that names an imported type or interface is never a built-in type's name
  (`reserved-type-name`), as in `import shapes.Point as Int`, so `Int` means the built-in
  type in every file.
- **Case is grammar in the path too.** A `snake_case` last segment names a module and an
  `UpperCamel` one names a type, and the binding takes that segment's class whether or
  not `as` is written: `import lexer.TokenKind as tok` is a naming error.
- An import whose path does not resolve, such as `import std.nope`, is `unknown-module`
  or `unknown-type`. It binds nothing, but its name is a mark: uses of it report nothing
  further, and every query answers around it
  ([ADR-0119](../decisions/0119-a-rejected-import-is-a-mark.md)). There are no glob or
  selective imports: `import std.fs.*` and `import std.fs.{read_text}` are
  `no-glob-imports`, and the import is read as `import std.fs`, which is what its fix-it
  writes.
- Project module path components and their real `.wzi` filename stems are canonical
  `snake_case`. Renaming a module changes the path, filename, and every resolved import
  as one project transaction. An import without `as` binds the module's name, so the
  rename renames that binding and its qualified uses too, and is refused with the
  collision named when the new name is already bound in an importing file. An import
  binding rename changes only its binding and qualified uses: a bare import gains the
  `as` the new name needs, and an alias renamed to its last segment is removed.

## Visibility and module-level constants

Items are module-private by default; `pub` exports:

```wzi no-parse
pub struct Point { x: Float, y: Float }

pub fn area(p: Polygon) -> Float { ... }

fn helper() { ... }        // private to this module
```

A `pub` item's **signature may not name a private type**, which is `private-in-public`.
The rule covers function parameters and returns, struct fields, enum payloads, and
annotated public constants. It prevents a public item from exposing a type the importing
module cannot name. Mark the type `pub` or keep the item private; the diagnostic points
to the exporting signature.

### Opaque public types

`opaque` seals a nominal type's representation while keeping the type itself public:

```wzi
pub opaque struct ReadCap {
    root: String
}
```

It may modify a `struct`, `enum`, or `resource` declaration after optional `pub`. Inside
the defining module the declaration is transparent. Outside it, fields, variants,
constructors, shorthand, and structural patterns are inaccessible; values can still be
bound, passed, returned, stored where their mode permits, and used through public
operations from the defining module. `pub opaque` may appear in a public signature even
when its hidden representation names private types.

Opaque declarations are nominal and generative. Across the boundary they derive none of
`Show`, `Eq`, `Ord`, `Hash`, or `Data`; an opaque non-resource is `Copy` exactly when its type
arguments are, while an opaque resource is never `Copy`. Construction or pattern access
outside the module is `sealed-representation`, with the declaration and visible producer
operations named.
A public ordinary opaque declaration whose hidden representation does not satisfy `Copy`
when every type parameter is `Copy` is `opaque-copy-contract`; linear hidden state must use
`opaque resource`. A private opaque declaration is transparent inside its only accessible
module and may therefore be structurally linear.

The compiler enforces this boundary in checking, construction, patterns, trait
availability, and cross-module diagnostics. The capability runtime can therefore reuse
the ordinary `pub opaque` mechanism rather than receiving a privileged representation.

Constants are **top-level `let`** ([ADR-0021](../decisions/0021-calls-and-constants.md)).
They are restricted to compile-time-evaluable expressions, so no initialization order exists:
literals, other constants, constructors, arithmetic, and lists, maps and tuples of those. A
function call, even to a pure prelude function, a closure, `spawn`, `scope` and a read of a
runtime value's field are `const-expr`; compile-time evaluation of pure functions is a separate
design ADR-0021 leaves open. Default arguments follow the same rule. Naming is `snake_case`,
like every value binding
([ADR-0074](../decisions/0074-top-level-let-uses-value-case.md)). Top-level `var` does not exist:
global mutable state is impossible.

```wzi
let max_retries = 3
pub let default_port = 443
let origin = Point(x: 0.0, y: 0.0)

let t = now()      // error[const-expr]: ... holds literals, constants, constructors,
                   //   arithmetic and collections of those, and calls no function
```

## Program limits

A program over one of these limits is refused. Each limit depends only on the sources and the
declared compiler profile, so every tool gives the same answer under one profile
([ADR-0177](../decisions/0177-three-kinds-of-compiler-limit.md)).

| Limit | Value | Refusal |
| --- | ---: | --- |
| Nesting of blocks, expressions, patterns, types and `if` chains, counting what encloses a construct | about 256 levels | `nesting-limit`, once per file; the rest of the file is still checked |
| Nodes in one type, counted through bindings and call results, where a struct or enum is one node | 512 | `type-size-limit`, once per body; the type becomes a mark and the rest of the body is still checked |
| Patterns of type arguments one struct or enum needs to decide whether it can hold a value ([chapter 3](03-types.md)), counted in rounds as [ADR-0227](../decisions/0227-inhabitation-is-a-program-limit.md) defines | 1,024 | `inhabitation-limit` on the declaration; no `unconstructible-type` is reported for that program |
| Bytes in one source | 134,217,728 | `compiler-program-limit` |
| Modules | 4,096 | `compiler-program-limit` |
| Import edges | 65,536 | `compiler-program-limit` |

The last three values are the default profile's and its ceilings: `--compiler-limits` may lower them
([tooling](../design/tooling.md#declared-compiler-profile)).

Modules and import edges count the program the entry reaches, in program order: the entry, then the
modules it imports breadth-first in the order the imports are written, then the prelude, then each
standard module those modules import, in the order they import it. Each module counts once, with
all its imports, and a program over both limits is refused for the one it passes first in that
order. A module the entry does not reach is not part of its program.

The answer limits are not program limits. `diagnostics` counts what one checked program's answer
holds, and a reply that merges several programs' answers is bounded by `answer_bytes`.

## Standard surface inventory

The authoritative [prelude and primitive inventory](prelude-inventory.md) is generated
from the compiler's builtin tables, checked-in Wizzy prelude, standard modules, effect
origins, and behavior facets. Regenerate it with
`cargo run -p wizc --example prelude_inventory > docs/spec/prelude-inventory.md`.
It includes every overload and type, not a hand-maintained subset.

`map`, `filter`, `slice`, and `sort_by_key` are ordinary Wizzy functions in the prelude;
callbacks therefore run on the guest stack and may suspend. Bootstrap operations include
sorted `fs.list_dir`, exact non-newline `io.eprint`, and structured `exit`.

A file has a byte form beside its text form. `fs.read_bytes(path)` returns the whole file
as `Bytes` ([chapter 3](03-types.md#bytes)), exactly as stored, and `fs.write_bytes(path,
data)` replaces the file with `data`. They carry `fs.read` and `fs.write` and fail with
the same `fs.Error` as `fs.read_text` and `fs.write_text`. `fs.read_text` of a file whose
bytes are not UTF-8 returns `Err(Other(...))`; read such a file with `fs.read_bytes`.

Standard output and input have exact forms beside `print` and `io.read_line`
([ADR-0215](../decisions/0215-standard-output-and-input-are-exact-byte-streams.md)).
`io.write(text)` and `io.write_bytes(data)` put exactly those bytes on standard output,
with no newline added. Output may be held by the host until `io.flush()`, a newline the
host's line buffering acts on, or the end of the run, so a program that answers a reader
waiting on its output flushes. `io.read_bytes(n)` returns exactly `n` bytes of standard
input as `Some(Bytes)`, fewer only when input ends first, and `None` when input has
already ended; `io.read_bytes(0)` is an empty `Some`, and a negative `n` traps.
`io.read_until(byte, n)` is `io.read_bytes(n)` that stops after the first `byte` it reads, so
a line of bytes of at most `n` is one call. `io.read_line`, `io.read_bytes` and `io.read_until` read one stream, so a header line followed by a body of
a stated length is two calls. `io.read_line()` is a `Result<String?, Utf8Error>`: `Ok(None)`
once input has ended, and `Err` for a line that is not UTF-8, whose bytes are consumed and whose
`at` is the offset in the line of the first byte that is not; the next call reads the next line. Each has a `Console` form that takes the capability first,
and all carry the `io` effect. So does `io.is_terminal(stream)`, which answers whether the
standard stream `io.Stream.Input`, `Output` or `Error` is a terminal. It describes the stream the
run actually uses: output a tool captures, as `wzi test` captures a test's, is never a terminal,
and a simulated host answers `false` for every stream its world does not name.

`fs.canonical(dir, path)` answers where `path` leads beneath `dir`: every link followed and every
`.` and `..` resolved, written as the names below `dir` joined by `/`, and `.` for `dir` itself.
`fs.canonical_entry(dir, path)` resolves all but a final name the same way and keeps that name as
written, unfollowed and not required to exist; a path that ends in `/`, `.` or `..` resolves
whole. Both carry `fs.read`, like `fs.stat`. A link that leads outside `dir` is denied as every
operation beneath a directory is, never answered with an outside path. The forms that take no
`Dir` answer an absolute host path. A missing name is `NotFound`, and a loop of links or a file
where a directory belongs is `Other`. On a Unix host nothing a path names is opened to answer it;
on Windows the host opens a handle to ask about a name and reads nothing from it.

What holds on every host is the form with a `Dir`: it resolves one name at a time, a `..` after a
link from where the link leads, and it keeps each name in the case it was written. The forms
without a `Dir` follow the host's own rules. A host whose names ignore case answers the case on
disk, and Windows resolves a `..` as text before following the link in front of it, so
`fs.canonical("a/link/..")` names `a` there and the link's target's parent elsewhere. On Windows
`fs.canonical_entry(path)` refuses, as `Other`, a last name ending in a dot or a space, holding a
`:`, or naming a device such as `nul`, verbatim `\\?\` paths included.

An entry point is one of four signatures:

```wzi no-parse
fn main()
fn main() -> Result<(), E>            // where E: Show
fn main(caps: Caps)
fn main(caps: Caps) -> Result<(), E>  // where E: Show
```

`Err` writes the shown error to host stderr and returns process code 1. This is host
outcome mapping, not an implicit guest `io` or `proc` operation
([ADR-0105](../decisions/0105-entry-errors-are-host-outcomes.md)).

`Caps` is the **root capability**: a compiler-owned `pub opaque` prelude type whose only
value is minted by the launch that authorized the run and passed to `main`
([ADR-0123](../decisions/0123-a-root-grant-is-what-was-checked-and-permitted.md)). It
holds the effects of the host operations reachable from `main` in the verified image, with
bounds derived from the launch flags. A namespace grant covers the reached effects under
that namespace. The root records the effects and their bounds in canonical order
([ADR-0237](../decisions/0237-a-launch-is-derived-from-the-verified-image-it-runs.md)).
The launch passes it in without an effect-trace event, entropy draw, or scheduling decision,
so production, simulation, and replay all see the same value.

The parameter is taken by value, carries no default, and `main` is never generic. What
identifies it is the compiler's own nominal type, not the spelling: `Caps` is a reserved
type name, so no module declares one, and no other type opens the entry ABI.

Because [ADR-0081](../decisions/0081-opaque-types-seal-construction.md) seals it, guest
code may bind, copy, pass, return, and store a `Caps`, which is `Copy`, but has no
constructor, no field access, no structural pattern, and no `Show`, `Eq`, `Ord`, `Hash`, or
`Data`. Narrowing it is a function of the module that owns the narrower value, overloaded
on its first parameter ([ADR-0184](../decisions/0184-a-capability-is-a-value-its-minting-module-narrows.md)):
`fs.read_only(caps, "./data")` answers `Result<fs.Dir, fs.Error>`, `fs.read_write` the same
with write rights, `env.vars(caps)`, `time.clock(caps)`, `random.source(caps)` and
`io.console(caps)` answer `env.Vars`, `time.Clock`, `random.Source` and `io.Console`.
Each is an ordinary `pub opaque` value, `Copy`, and a function that takes one carries its
effect: `dir.read_text(path)` resolves to `fs.read_text(dir, path)` through the type's home
module, and `fs.read_only(dir, path)` narrows a directory to a subdirectory.
`env.names(vars)` lists the variable names `vars` may see in String order, leaving out any name
that is not valid Unicode, since no `String` can name it; it has no failure. A
capability holds the rights it was narrowed to, and an operation outside them is
`Err(fs.Error.Denied(Denial))` rather than a panic: the `Denial` names the `operation`, the
`required` right, what is `granted`, and the `Enforcer` that stopped it. A path that is
absolute or contains `..` is denied before any host call, a symlink that leaves the
directory is denied by the host (`HostEnforcement`), and a host that cannot give that
guarantee answers `Unsupported`. A launch flag `--allow fs.read:./data` bounds what the root
may narrow to, and refuses a program that also reaches `fs.read` through an ambient form. `fs.File` is an opaque resource opened through a directory and closed
exactly once on every exit. A capability crosses into another task only inside
`Delegated<C>`: `delegate(cap)` wraps it and `receive(d)` unwraps it, a function value whose type
has no `uses` holds none
([ADR-0211](../decisions/0211-a-function-type-with-no-uses-holds-no-capability.md)), and
`revocable(dir)` answers a forwarding view and a `Revoker` resource whose `close` revokes
every copy of the view. Only an `fs.Dir` is revocable today: it is the one capability whose
primitives check a revoker chain, and the other capabilities hold no per-use state a caretaker
could withdraw. ADR-0184 names `revocable` for every capability, which is an open
amendment question. Portable bytecode v1 has a closed scalar
entry contract and refuses this signature with a dedicated build error
([portable bytecode](../design/portable-bytecode.md)); `wzi run` executes such a program,
and a zero-parameter `main` remains portable.

A test block takes no parameters or one, `test "name" (caps: Caps) { ... }`, and that
parameter receives a root minted for the block alone from the block's own canonical ground
effects, under the same launch flags as `main`; no expression makes a `Caps`, so a block
without the parameter reaches only the ambient surface however its run was narrowed.

`std.fs.Error` is the public transparent enum `NotFound(String)`,
`PermissionDenied(String)`, `Other(String)`, `Denied(Denial)`, `Unsupported(String)`, `Changed(String)` or `Unsynced(String)`. The first two payloads are the requested
path; `Denied` is a capability refusing an operation; `Other` carries `"{path}: {host-message}"`; `Unsupported` carries the requested path
when the host cannot honor the request, such as listing a directory that holds a name that is not valid Unicode; `Changed` says a name no
longer held what the caller observed, so nothing changed; `Unsynced` says the change was made but the host did not confirm it durable
([host semantics](../design/host-semantics.md)). `std.process.Error` carries `Unsupported(String)` the same way. A module import permits the fully
qualified `fs.Error.NotFound(path)` spelling. Importing the type itself, as
`import std.fs.Error as FsError`, permits `FsError.NotFound(path)` and brings its variants into bare construction and pattern scope
under the ordinary ambiguity rules.

Each standard module declares the nominal effect identities its primitives carry. The
compiler has builtin primitive descriptors but no closed list of user-declarable effect
names ([chapter 13](13-effects.md)).

`std.num` and `std.bytes` declare no effect. They hold numeric operations most programs never
call ([chapter 3](03-types.md)): `std.num` the `wrapping_` and `saturating_` families and the raw
float functions, `std.bytes` the endian accessors on `Bytes`. A call is written with the value
first, `num.wrapping_add(a, b)`, and an overloaded name selects by that first argument.

`std.json` is a standard module written in Wizzy rather than built into the compiler. The
compiler carries its source, as it carries the prelude's, and `import std.json` (or an
import of a type inside it, such as `import std.json.Value`) adds that source to the
program once, however many modules import it. It is loaded, analyzed and checked like a
project module, under the same budgets and cancellation, and nothing outside the compiler
can supply it: a project file named `std.json.wzi` is an ordinary module, and an import
path that starts with `std.` never names one. Its interface and codecs are described in
[chapter 10](10-traits.md#derived-json).

`std.secrets` is built into the compiler and declares `secrets`; `std.crypto` is a standard
module written in Wizzy the way `std.json` is, with no effect: SHA-256, SHA-512, HMAC-SHA256
and Ed25519 signing and verification, whose published vectors are corpus programs
([chapter 13](13-effects.md#secrets)).

`std.net` is built into the compiler and declares `net.connect` and `net.listen`
([chapter 13](13-effects.md#network-access)); `std.http` is a standard module written in Wizzy the way
`std.json` is, with no effect of its own: it carries the `net.connect` of `http.send`, `http.get` and `http.post_text` and
the `net.listen` of `http.serve` that the `net` primitives it calls carry.
The three-argument `http.serve(caps, listener, handler)` takes a `transfer fn(Request, Caps) -> Response`.
It delegates `caps` to each connection task, and the handler's actual effects join its caller's row.
The two-argument form accepts an authority-free handler.

`http.send(endpoint, request)` accepts a method, a path with optional query, headers and a byte
body in an `http.Request`. It returns one `Result<http.Response, http.Error>`, including redirects
as responses. The endpoint fixes the host, port and path prefix. The client sets the host and
owns framing, connection management and protocol negotiation. It refuses caller headers named
`Host`, `Connection`, `Content-Length`, `Transfer-Encoding`, `Trailer`, `Upgrade` or `Expect` and
does not open tunnels. The text helpers follow up to five redirects within the endpoint.

Each connection carries one exchange. A reader accepts a single chunked transfer coding and
refuses a message that also declares a length. The body limit is 1 MiB after decoding. The head
and the chunk metadata have separate 8 KiB limits. Extensions and trailers do not enter the
body or the header list ([ADR-0262](../decisions/0262-http-exchanges-bound-framing-and-keep-request-headers-on-one-hop.md)).

`std.date` is a standard module written in Wizzy with no effect: UTC civil dates, `from_unix` and
`to_unix`, `weekday`, and RFC 3339 `format` and `parse` ([ADR-0201](../decisions/0201-std-date-is-civil-utc-arithmetic.md)).
`weekday` and `to_unix` panic on a date or time that does not exist, as `days_in_month` does on a
month that is not one.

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
