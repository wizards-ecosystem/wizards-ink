# Wizzy v0.3 Spec, 14. Packages

This chapter defines the package file, the lockfile, version resolution, the directory
registry, the artifact cache, and how a graph of packages becomes one program.

Decisions: [ADR-0189](../decisions/0189-a-package-is-a-directory-resolved-by-minimal-version-selection.md),
[ADR-0133](../decisions/0133-an-interface-is-conformed-to-explicitly.md),
[ADR-0129](../decisions/0129-a-conventional-host-runs-open-and-a-build-runs-sealed.md),
[ADR-0009](../decisions/0009-layered-authority.md), and
[ADR-0177](../decisions/0177-three-kinds-of-compiler-limit.md).

## Three names

The **package file** is the hand-written `wzi.toml`. The **authority manifest** is the report
`wzi capabilities` derives from the effect system and is never hand-written
([chapter 13](13-effects.md)). The **lockfile** is `wzi.lock`, written only by `wzi add` and
`wzi update`.

A package is a directory with a `wzi.toml` and a `src/`. A directory with no `wzi.toml` is the
single-package project of [chapter 9](09-modules.md) and keeps working as it did.

## The package file

The file is a strict subset of TOML read by an in-tree parser: `key = value` lines, `[table]`
and `[[table]]` headers, comments, and the values below. A multi-line value, a dotted key or
header, a date, a float, and a signed or underscored integer are `invalid-package-file`, with
the line and column. A file is at most 1 MiB, a string 4,096 bytes, and an array or inline
table 64 elements.

| Value | Spelling |
| --- | --- |
| string | `"text"` with `\"`, `\\`, `\n`, `\t`, `\r` and `\uXXXX`, or `'literal'` |
| integer | decimal digits, no leading zero |
| boolean | `true` or `false` |
| array | `["a", "b"]` of scalars |
| inline table | `{ key = "value", list = ["x"] }` |

The schema is closed. An unknown key or table anywhere is `error[unknown-package-field]` at the
line and column of the key or header, a key set twice is `duplicate-package-field`, a value of
the wrong kind or form is `invalid-package-field`, and a required key that is absent is
`missing-package-field`.

```toml
[package]
name = "inventory"
version = "0.3.0"

[dependencies]
png_codec  = { version = "1.4.0" }
sqlite     = { version = "2.0.1", registry = "main", targets = ["windows", "linux", "macos"] }
local_util = { path = "../local_util" }

[registries]
main = { path = "../registry" }
```

- `[package]` holds `name` and `version`. A name is a Wizzy identifier: a letter, then letters,
  digits or `_`, at most 64 bytes, and not a keyword. `std` is `reserved-package-name`. A version is
  `major.minor.patch` in decimal with no leading zeros and no prerelease.
- `[dependencies]` holds one inline table per dependency. The key is the package's name and the
  namespace its modules are imported under. `version` is a minimum, `registry` names a key of
  `[registries]` (default `main`), and `targets` is a subset of `windows`, `linux` and `macos`.
  `{ path = "..." }` names a directory and holds no other key. A dependency naming its own package
  is `self-dependency`. Two dependency keys that read alike (case, `_`, and `0`/`1` for `o`/`l` are
  ignored) are `confusable-name`. The same key twice is `duplicate-package-field`, and
  `two-majors-in-one-importer` when its versions differ in major.
- `[registries]` maps a registry name to `{ path = "<directory>" }`, relative to the root package.

`[registries]` belongs to the root package: in a dependency's file it is `root-only-table`, never
ignored. A path dependency belongs to the root too: elsewhere it is `path-dependency-not-root`.
Registry names are those of the root package's table for the whole build.

## Resolution

A dependency's identity is `(registry, name, major)`. The resolver takes, for each identity, the
greatest minimum reachable from the root package, to the fixpoint:

1. Start with the root package's requirements.
2. Add the requirements of each selected version, read from that version's own `wzi.toml`.
3. Repeat until the selection stops changing.

Versions are totally ordered within a major, a requirement names a version that must exist, and
each round is a function of the previous selection alone, so the result is the same under every
order of requirements and of the index. The resolver never chooses a version no requirement names.
There are no features and no solver. A selection that has not settled within 258 rounds, or that holds
more packages than the `modules` program limit allows, is a typed stop under [ADR-0177](../decisions/0177-three-kinds-of-compiler-limit.md).

| Refusal | When |
| --- | --- |
| `unknown-version` | A requirement names a version the registry does not hold |
| `yanked-version` | The selection would introduce a yanked version. A version already in `wzi.lock` still builds |
| `unknown-registry` | A dependency names a registry the root's `[registries]` lacks |
| `dependency-cycle` | Packages depend on each other, named in order |
| `self-dependency` | A package depends on itself, or the root package is also a dependency |
| `dependency-shadows-module` | A package has a module with the name of one of its dependencies |
| `package-identity-mismatch` | An artifact's `wzi.toml` is not the name and version that asked for it |
| `confusable-name` | Two packages of one build read alike |
| `two-majors-in-one-build` | A build would hold two majors of one package |
| `compiler-program-limit` | The build list exceeds the program limits of [chapter 9](09-modules.md) |

A build holds one major of a package until a package scope reaches every phase of the checker.

## The lockfile

`wzi.lock` is written by one emitter with a fixed key order, so equal resolutions are equal
bytes:

```toml
lock = "wizzy.lock-v1"
toolchain = { version = "0.0.1" }
root = { name = "inventory" }

[[package]]
name = "mathx"
version = "1.1.0"
source = "registry:main"
tree = "01572f94e301405ddd760ae2fdb1b00b695b56fe485fba137292a7eb7df50b1e"
```

Rows are ordered by name, major and source. A `source` is `registry:<name>` or `path:<directory>`.
The lock lists every package of the graph, whatever the host, so the graph does not depend on it.

Every command that loads a project re-resolves from `wzi.toml` using only the locked artifacts and
refuses unless the result is exactly the lock. A mismatch is `error[lockfile-stale]`, naming the
disagreement and the fix, `wzi update`. A cached file that does not hash to its name is
`artifact-mismatch`. A package with no dependencies needs no lock. A lock that exists must match.
`wzi add` and `wzi update` are the only commands that write it.

## The directory registry

The protocol is `wizzy.registry-v1`. A registry is a directory:

```text
registry.toml                       protocol = "wizzy.registry-v1"
index/<name>/versions.toml          [[version]] rows: version, tree, yanked
artifacts/<tree-digest>/            the package directory itself
```

`wzi publish --registry <dir>` reads the package as a dependency (a path dependency or a
`[registries]` table is refused), writes `artifacts/<tree-digest>/` whole, and writes the index
last. A publish that stops earlier leaves no row an index consumer could read, and publishing
the same contents again changes nothing. Different contents for a published version are
`version-exists`, and a name that reads like one the registry holds is `confusable-name`.
`wzi yank` sets or clears a row's `yanked` flag. A yank stops new resolutions from choosing the version
and does not remove its artifact.

## Tree digests and the cache

An artifact's identity is its **tree digest**: the SHA-256 of the listing, sorted by path, of
`path\0sha256(content)\n` for every file, with `/` separators and the digests in lowercase
hexadecimal. A project's `.wzi/` directory and `wzi.lock` are not part of its tree. A symlink
anywhere is `symlink-in-package`, and a tree of more than 4,096 files or 64 MiB is `program-limit`.

The cache is `<project>/.wzi/cache/<tree-digest>/`. An entry is written beside its final name and
moved into place whole, so a stopped request leaves no entry. Loading a project re-hashes each cached
tree it uses. Without `--offline` a command first copies the locked artifacts the cache lacks from
their registries, verifying each; with `--offline` a miss is `error[not-cached]` and no registry is
read. A build from an empty cache with its registry present, and a build from a full cache with the
registry gone, give the same program.

## The package graph

A module of the root package is named by its file. A module of a dependency is named
`<package>.<file>`, and only the dependency's `src/` is loaded. An import resolves in this order:

1. `import std.<module>` names the standard library.
2. `import <module>` names a module of this package.
3. `import <dependency>.<module>` names a module of a dependency this package's file declares.
4. Anything else is `unknown-module`. A dependency this package does not declare is refused at
   load, naming the import's line and column, even when another package declared it.

`duplicate-module` is checked within each package. A conformance belongs to the package that
declares its type or its interface ([chapter 10](10-traits.md#interfaces)): a package that declares
neither is `foreign-conformance`, whichever other package does. The program limits of
[chapter 9](09-modules.md) count the modules and import edges of every package of the graph,
in program order.

A dependency active on the host is one reached by edges whose `targets` are empty or name the
host. The lock holds the union.

## Program identity

`wzi capabilities --json` reports a `dependencies` section for a package project: the
toolchain, the root package, each active package with its version, source and tree digest, and
an `identity`, the SHA-256 of the toolchain, the root package's tree, the lock's bytes, and the
tree of each active package. The identity is the same on every host and on a clean rebuild, and
it changes when any of its inputs does.

## What this chapter does not decide

Git sources, network registries, features, and a `language-level` key are not decided. The
policy, acknowledgment and trust tables, build plugins, signatures, and the authority facts a lock
row may carry belong to the records
[ADR-0190](../decisions/0190-the-install-diff-has-six-facts-three-dispositions-and-one-hard-line.md),
[ADR-0191](../decisions/0191-a-build-plugin-is-a-wizzy-program-with-a-declared-sandbox.md) and
[ADR-0192](../decisions/0192-package-integrity-is-identity-signature-and-drill.md), and the
schema above rejects them until they land.
