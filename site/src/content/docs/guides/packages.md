---
title: Packages
description: Publish a package to a directory registry, depend on it from another project, pin the resolved build in wzi.lock, and rebuild from the cache with the registry gone.
sidebar:
  order: 3
---

A package is a directory with a `wzi.toml` and a `src/`. A project depends on a package by
name, `wzi.lock` pins exactly which files that name meant, and every command checks the pin
before it runs anything. This guide publishes one package and uses it from another. It needs
a built `wzi` on `PATH`; no other tool is involved.

Registry and package-cache directories need atomic publication that preserves existing
entries. Under WSL, keep the project and registry in the Linux filesystem. Windows-mounted
filesystems can reject the operation required by the Linux driver.

## Publish a package

`wzi new` writes a `wzi.toml` with the project's name and version `0.1.0`. A package that other
projects import keeps its modules in `src/`; replace the scaffold's entry module with one:

```sh
wzi new mathx
printf 'pub fn double(x: Int) -> Int {\n    x * 2\n}\n' > mathx/src/arith.wzi
rm mathx/src/main.wzi mathx/tests/main_test.wzi
cd mathx
wzi publish --registry ../registry
```

```text
published mathx 0.1.0 (764dbc45ce0c9f267b53c1c8519a4ad4f23170aae1f60b4897ca724953c85f18)
```

A registry is a directory, and publishing to a directory that is absent or empty makes it one.
The hexadecimal name is the package's **tree digest**, a SHA-256 over its `wzi.toml` and every file of
its `src/` (a `.git/`, `target/`, `tests/` or `.env` beside them is neither hashed nor published), so the
registry holds `artifacts/764dbc45.../` and an index row naming that digest. Publishing the
same contents again prints `already published`; different contents under a published version
are refused with `version-exists`, and a version smaller than its public changes need is refused with
`mislabelled-version`, which prints the changed items and the version required.

## Depend on it

In the project that uses the package, name the registry in `wzi.toml` and let `wzi add` write the
requirement and the lock:

```sh
cd ..
wzi new app
printf '\n[registries]\nmain = { path = "../registry" }\n' >> app/wzi.toml
cd app
wzi add mathx
```

The final two lines follow the [install report](#see-what-an-install-changes).

```text
locked 1 package
  mathx 0.1.0
```

`wzi add` adds `mathx = { version = "0.1.0" }` to `[dependencies]`, resolves the requirement
against the registry, copies the package into `.wzi/cache/`, and writes `wzi.lock`. Without
`--version` it requires the latest version the registry has that is not yanked. The dependency's name is
the name its modules are imported under. Replace `src/main.wzi` with this program, and delete
`tests/main_test.wzi`, which tests the greeting it replaces:

```wzi
import mathx.arith

fn main() uses io {
    print("{arith.double(21)}")
}
```

```sh
wzi run
```

```text
42
```

A dependency's modules come from its `src/` only, and a package imports only the dependencies its
own `wzi.toml` names, even when another package it uses depends on a third.

## Rebuild without the registry

`wzi.lock` and `.wzi/cache/` are all a build reads. Move the registry away and run again with
`--offline`, which never reaches a registry:

```sh
mv ../registry ../registry.away
wzi run --offline
```

```text
42
```

With the registry still away, move the cache aside with `mv .wzi .wzi.away`.
The same command now stops:

```text
error: not-cached: .wzi/cache/764dbc45...: the artifact is not cached: run without `--offline` once, with its registry reachable
```

Restore both directories before the next example.

```sh
mv .wzi.away .wzi
mv ../registry.away ../registry
```

Without `--offline`, a command first copies the locked artifacts the cache lacks from their
registries, checking each against its digest, so a fresh checkout builds from the lock and the
registry alone. The cache is re-hashed whenever a project loads, and a changed file is
`artifact-mismatch`. `.wzi/` is local state: keep it out of version control.

## See what an install changes

`wzi add` and `wzi update` print what the install changes in six facts of every package before they
write the lock. For the package above:

```text
mathx 0.1.0 (new)  required by: app -> mathx
  declared   none
  inferred   none
  native     none
  build      none
  provenance +registry main  WARN
  artifacts  +tree 764dbc45...
unchanged permissions never imply benign behavior
```

A first install shows all six facts. An upgrade shows only what changed, `+` for what a fact gained and
`-` for what it lost, and the path of packages from your direct dependency (`required by: app -> a -> b`)
says why a transitive package is there. A change that only removes authority is always accepted.

The root `wzi.toml` chooses what each fact does with a `[policy]` table. `allow` applies a change, `warn`
(the default for `declared`, `inferred`, `native` and `provenance`) marks it `WARN`, and `deny` refuses it:

```toml
[policy]
inferred = "deny"
artifacts = "allow"
```

A refused install writes nothing and lists the command that accepts each change:

```text
error: policy-denied: a `deny` policy refuses these changes until each is acknowledged; to accept one, run:
  wzi audit --acknowledge image_tools@2.1.0 inferred 7d2c...e0
```

Review the change before running the command. It records an `[[acknowledgment]]` in `wzi.lock`
for that package, version, fact and digest. In a terminal, `wzi add` and `wzi update` can ask for
approval. Use `--non-interactive` to get the commands without a prompt, as in CI.

**Audit the whole lock after an update.** Suppose you set both `artifacts` and `provenance` to
`"deny"`. A new version from the same publisher can change the code without changing its
permissions. The update asks you to review the new tree. Once you accept it and repeat the
update, `wzi audit --offline` also asks you to review the publisher for that version. The audit
checks every fact as on a first install. Approval of the previous version stays with that version.

The audit exits 1 while any `deny` lacks an acknowledgment. It lists
[withdrawals recorded in the lock](#withdraw-a-version) and refuses a lock whose recorded
facts differ from what the packages declare and exercise. A dependency whose public functions
reach code that does not resolve cannot be assessed.

## Generate code with a build plugin

A build plugin is a Wizzy package that writes files during a build, and a package has no other way to run code
at build time. The project names a step, and the plugin package declares what it may do:

```toml
# wzi.toml of the project
[dependencies]
wizzy_schema = { path = "../wizzy_schema" }

[build.schema]
plugin = "wizzy_schema"
inputs = ["schema/*.json"]
outputs = ["src/records.wzi"]
```

```sh
wzi update
wzi audit --trust
```

`wzi audit --trust` runs the plugin in a fresh staging directory that holds a copy of the files `inputs` names,
checks that it wrote exactly the declared `outputs`, runs it a second time if it declared `reproducible` and
compares, then places the files and records a `[[trust]]` row in `wzi.lock`. Until then every command that loads
the project refuses with `missing-trust`, and it refuses again when the plugin, an input, a tool or a generated
file changes. A plugin that fails, panics, is cancelled or writes a file it did not declare leaves nothing behind.

The plugin sees its staging directory and nothing else, and `wzi` refuses to start it if it uses an effect its
`[plugin]` table does not imply. A declared tool is different: it is an external program that inherits your
authority, and the trust row pins its sha256 and nothing else confines it. The example plugin is
`examples/v0.3/packages/wizzy_schema`.

## Use a native library

A native package is a binding that Wizzy source declares and a library that the consumer builds. Two example
plugins do the work. `wizzy_binding` renders the contract you write in `native/zstd.json`, clause by clause, as
`src/zstd_binding.wzi`; nothing is read from a C header. `wizzy_native_build` compiles the C sources a
`native/zstd.build.json` names with `cc`, and the step says which output is the library a binding loads:

```toml
[build.zstd]
plugin = "wizzy_native_build"
inputs = ["native/zstd.build.json", "native/zstd/lib/common/*.c", "native/zstd/lib/common/*.h"]
outputs = ["native/libzstd.so"]
libraries = { libzstd = "native/libzstd.so" }
```

`wzi audit --trust` builds the library and records its sha256 and target in the step's trust row, next to the sha256
of `cc` as `PATH` resolves it. **`cc` is an external program and inherits your authority:** the plugin may start only
the tools it declares, and nothing confines what they do. `wzi run` hands the locked libraries to the launch, which
opens a library only if its bytes hash to the row, so a rebuilt or replaced file is `missing-trust` until you trust
it again. The install diff lists each `binding` a dependency declares and the library it loads, so a dependency that
changes its library shows a `native` change under the same class, and `max_evidence` and `build_from_source` bound
the graph: a native package ships its binding as source and never its library.

## Sign releases and pin the registry

A signature says who published a release. A registry has a key, each package has a publisher, and the
registry's signed `owners.toml` says which publisher answers for which versions. A release published without
a key stays unsigned. For this exercise, publish `mathx` into a separate registry.
From the `mathx` directory, create two disposable keys outside the checkout. Each
`wzi key` prints a public key and writes its private seed to a new file, owner-only on Unix.

```sh
keys=$(mktemp -d)
wzi key "$keys/publisher"
wzi key "$keys/registry"
wzi publish --registry ../signed-registry --key "$keys/publisher" --registry-key "$keys/registry"
```

```text
published mathx 0.1.0 (764dbc45...) signed by ed25519:Zm9v... (registry key ed25519:YmFy...)
```

`--registry-key` is needed only when the registry must list a new owner, the first time a name is published or
when it changes hands. Keep the seed files private. In a new consumer's `wzi.toml`, pin the
registry's public key. Copy the full `ed25519:...` value after `registry key`, without the closing parenthesis.

```toml
[registries]
main = { path = "../signed-registry", key = "ed25519:..." }
```

With the key pinned, every release that registry serves must be signed by the publisher its owner list names,
or the install stops (`unsigned-release`, `publisher-not-owner`, `manifest-digest-missing`, `signature-invalid`). The
signature covers the release's tree and the digest of its `wzi.toml`, so even a version the build never fetches
(it is read for its requirements alone) cannot be edited in the registry (`manifest-mismatch`). The lock records the
registry key, the publisher key and the signature, and every command re-verifies them offline. A publisher
change shows as a `provenance` change in the diff, so `provenance = "deny"` turns a namespace transfer into
an acknowledgment. Three more `[policy]` keys bound the whole graph:

```toml
[policy]
require_provenance = "signed"       # every registry package verified under a pinned key
max_evidence = "component-enforced" # no dependency's source declares trusted or opaque native code
build_from_source = true            # registry packages hold Wizzy source and nothing prebuilt
```

### What the lock verifies

It verifies that the bytes are the ones the lock names (the tree digest), that they were signed by the key the
registry's signed list names for that version, and that the registry key is the one you pinned. Protect
the publisher key: a stolen publisher key signs a malicious release as validly
as an honest one, and the diff then shows an unchanged publisher, unchanged authority and a new tree. Read the
`artifacts` line, set `artifacts = "deny"` for packages that matter, and review the diff. A yank stops new
installs of a version and leaves a locked one building, and `wzi publish` refuses a name that reads like a name
the registry holds, or is one edit from one when both have at least four letters.

## Program identity

`wzi capabilities --json` reports a `dependencies` section that names every package in the
build and an `identity`, one digest over the toolchain, your files, the lock, and the dependencies'
files. An excerpt:

```json
"dependencies": {
  "identity": "c6c3925d94fbb42bd198d1befbd274cbd6e4953a3aec89d75e49118f22405bdf",
  "toolchain": "0.5.0",
  "root": "app",
  "packages": [ { "name": "mathx", "version": "0.1.0", "source": "registry:main", "tree": "764dbc45..." } ]
}
```

The identity is the same after a clean rebuild, and it changes when anything it covers changes.
That is `tested` on Linux: a test builds a fixture package this way and compares the identities.

## When the lock and the package file disagree

Every command that loads a project, including `run`, `test`, `build` and `check`, checks `wzi.lock`
against `wzi.toml` using only the locked artifacts, and refuses unless the lock meets every requirement
and pins nothing that nothing reaches:

```text
error: lockfile-stale: wzi.lock: mathx 1.2.0 is required but 0.1.0 is locked: run `wzi update` to rewrite it
```

`wzi update` resolves again and rewrites the lock. `wzi update <name>` raises that dependency's
minimum to `--version`, or to the latest in the same major, and edits `wzi.toml` to say so. Only `wzi add`, `wzi update`,
`wzi audit --acknowledge` and `wzi audit --trust` write the lock.

Resolution takes, for each package, the greatest minimum any requirement names: if one dependency
needs `mathx` 1.0.0 and another needs 1.1.0, the build holds 1.1.0, whatever newer versions exist.
Adding a release to a registry changes nothing until a requirement asks for it.

## Withdraw a version

```sh
wzi yank mathx 0.1.0 --registry ../registry
```

A new project that asks for this version gets `yanked-version`. The artifact stays in the
registry, and the original `app` still builds with its locked version. In that project,
refresh the lock from the registry, then inspect it offline.

```sh
wzi update
wzi audit --offline
```

Both commands report `yanked mathx@0.1.0`. The audit reads the withdrawal from the lock,
so it cannot show a new withdrawal until the lock is refreshed. To move to a replacement
in the same major version, publish it and run `wzi update mathx`. To offer the original
version again, add `--undo` to the yank command.

## What is refused

| Code                                                                                                         | When                                                                                               |
| ------------------------------------------------------------------------------------------------------------ | -------------------------------------------------------------------------------------------------- |
| `unknown-package-field`                                                                                      | `wzi.toml` has a key or table outside the schema, reported at its line and column                  |
| `lockfile-stale`                                                                                             | The lock is absent or disagrees with `wzi.toml` or a path dependency                               |
| `not-cached`                                                                                                 | A locked artifact is not in `.wzi/cache` and `--offline` forbids fetching it                       |
| `artifact-mismatch`                                                                                          | A cached or served file does not hash to its name                                                  |
| `unknown-version`, `yanked-version`                                                                          | A requirement names a version the registry lacks, or one that was yanked                           |
| `dependency-cycle`, `self-dependency`                                                                        | Packages depend on each other or on themselves                                                     |
| `dependency-shadows-module`                                                                                  | A package has a module named like one of its dependencies                                          |
| `two-majors-in-one-importer`                                                                                 | One package names a dependency at two major versions                                               |
| `invalid-package-path`                                                                                       | A file of a package has a name some host cannot hold, or two names that differ only in case        |
| `registry-busy`                                                                                              | Another publish or yank holds the registry, or 100 of them landed first while this one was decided |
| `mislabelled-version`                                                                                        | A new release changes its public interface more than its version says                              |
| `incomparable-release`                                                                                       | A new release or the one before it cannot be read, and its major is not raised                     |
| `registry-changed`                                                                                           | From the Rust compiler of a source build: a release landed during comparison; publish again        |
| `reserved-package-name`, `confusable-name`                                                                   | A name is `std`, or reads like another package's or, at four letters or more, is one edit from it  |
| `owners-missing`, `owners-signature-invalid`, `unsigned-release`, `publisher-not-owner`, `signature-invalid` | A pinned registry serves a release it cannot show was signed by the owner it lists                 |
| `manifest-digest-missing`, `manifest-mismatch`                                                               | A pinned registry's row lacks the digest of its `wzi.toml`, or a lone `wzi.toml` does not match it |
| `owner-not-listed`, `registry-key-mismatch`, `owner-order`                                                   | A publish would sign as an unlisted owner, or with another registry key                            |
| `provenance-required`, `evidence-exceeds-policy`, `prebuilt-artifact`                                        | The graph breaks `require_provenance`, `max_evidence` or `build_from_source`                       |
| `unknown-module`                                                                                             | An import names a package this package does not depend on, reported by the checker on that import  |
| `policy-denied`                                                                                              | A `deny` in `[policy]` has no acknowledgment for a changed fact; the error lists the commands      |
| `missing-trust`                                                                                              | A build step has no trust row, or its plugin, inputs, tools or outputs changed since it was given  |
| `undeclared-output`, `undeclared-effect`                                                                     | A plugin wrote a file its step does not declare, or uses an effect its `[plugin]` does not imply   |
| `nonreproducible-plugin`                                                                                     | A plugin that declares `reproducible` wrote different outputs on a second run                      |
| `output-is-input`, `undeclared-native-compiler`                                                              | A step reads another step's output, or builds `libraries` with a plugin that declares no compiler  |
| `tool-not-found`, `tool-too-large`                                                                           | A declared tool is not on `PATH`, or is larger than the 256 MiB a build pins                       |
| `unassessable-authority`                                                                                     | A dependency's public function reaches code that does not resolve, so its authority is unknown     |

The [package chapter](../../reference/spec/14-packages/) states each rule, and the
[CLI reference](../../reference/cli/) lists the commands.
