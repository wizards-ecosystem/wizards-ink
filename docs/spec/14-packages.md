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
`wzi update` and `wzi audit --acknowledge`.

A package is a directory with a `wzi.toml` and a `src/`. A directory with no `wzi.toml` is the
single-package project of [chapter 9](09-modules.md) and keeps working as it did.

## The package file

The file is a strict subset of TOML read by an in-tree parser: `key = value` lines, `[table]`
and `[[table]]` headers, comments, and the values below. A multi-line value, a dotted key, a date and a
number are `invalid-package-file`, with the line and column. A header may be dotted, and the only dotted
table the schema holds is `[build.<step>]`. A file is at most 1 MiB, a string 4,096 bytes, and an array or
inline table 256 elements.

| Value | Spelling |
| --- | --- |
| string | `"text"` with `\"`, `\\`, `\n`, `\t`, `\r` and `\uXXXX`, or `'literal'` |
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

[policy]
inferred = "deny"
```

- `[package]` holds `name` and `version`, and may hold `level` and `toolchain`. A name is a Wizzy
  identifier: a letter, then letters, digits or `_`, at most 64 bytes, and not a keyword at any supported
  language level. `std` is `reserved-package-name`. A version is `major.minor.patch` in decimal with no
  leading zeros and no prerelease.
- `level` names the language level the package's modules are read at
  ([ADR-0217](../decisions/0217-a-package-names-its-language-level-and-a-minimum-toolchain.md)). Absent, it is
  the first level, `2026`. A level holds every form and every `prelude` and `std` declaration that compiles at
  it ([ADR-0122](../decisions/0122-the-freeze-covers-what-compiles.md)); `2026` therefore holds the graph
  domains `Arena`, `Handle`, `Graph` and `Link` with their operations, and an incompatible change to them is
  owed the same supported migration as any other. A level this toolchain does not read is `unsupported-level`, naming the level, the
  toolchain and the levels it reads. `toolchain` is the oldest release that builds the package, written as a
  version is; a newer toolchain builds it, and an older one is `toolchain-too-old`, naming both releases. Both
  refusals come before anything compiles, for the root and every dependency. `wzi new` writes both keys.
  Packages at different levels depend on each other in either direction, each read at its own level.
- `[dependencies]` holds one inline table per dependency. The key is the package's name and the
  namespace its modules are imported under. `version` is a minimum, `registry` names a key of
  `[registries]` (default `main`), and `targets` is a subset of `windows`, `linux` and `macos`.
  `{ path = "..." }` names a directory and holds no other key. A dependency naming its own package
  is `self-dependency`. Two dependency keys that read alike are `confusable-name`. Names read alike
  when they are equal after dropping `_`, lowercasing ASCII letters, and reading `0` as `o` and `1` and a
  capital `I` as `l` (so `mail` and `mall`, or `io` and `lo`, are different names, and `Ink` and `lnk` are
  not); the rule is closed and applies to dependency keys, to the packages of one build, and to the names
  of one registry. The same key twice is `duplicate-package-field`, and
  `two-majors-in-one-importer` when its versions differ in major.
- `[registries]` maps a registry name to `{ path = "<directory>" }`, relative to the root package, and
  optionally `key = "ed25519:<base64>"`, the registry key its releases must verify under
  ([Integrity and provenance](#integrity-and-provenance)). A registry name, like a build step's, is a letter,
  then letters, digits or `_`, at most 64 bytes.
- `[policy]` holds up to eight keys. `declared`, `inferred`, `native`, `provenance` and `artifacts` are each
  `"allow"`, `"warn"` or `"deny"` ([The install diff](#the-install-diff)); `require_provenance`,
  `max_evidence` and `build_from_source` bound the graph ([Integrity and provenance](#integrity-and-provenance)).
  Any other key, including one for build steps, is `unknown-package-field`, and any other value is
  `invalid-package-field`.
- `[audit]` holds one key, `opaque-native`, a list of binding names: the `opaque-native` bindings of the program
  whose run report (`--audit`) is not to warn about them ([Evidence](15-foreign-boundaries.md#evidence)). A name
  listed twice is `invalid-package-field`. A name that no binding of the checked program declares `opaque-native` is
  `unknown-opaque-binding`, refused at launch and at the name's position, because an acknowledgment for nothing is inert.
  An acknowledgment silences the warning and never changes the events, which keep their class.
- `[plugin]` and `[build.<step>]` declare build plugins ([Build plugins](#build-plugins)).

`[registries]`, `[policy]`, `[audit]` and `[build.<step>]` belong to the root package: in a dependency's file each is
`root-only-table`, never ignored. A path dependency belongs to the root too: elsewhere it is `path-dependency-not-root`.
Registry names are those of the root package's table for the whole build.

## Build plugins

Code that runs during a build is a **build plugin**: an ordinary Wizzy package whose `src/main.wzi` has
`pub fn main(caps: Caps)`, run by `wzi` on the VM under restricted mode
([ADR-0191](../decisions/0191-a-build-plugin-is-a-wizzy-program-with-a-declared-sandbox.md)). A package has no
lifecycle scripts: a `scripts` key or table is `unknown-package-field`. The consumer names a step, and the
plugin package declares what it needs:

```toml
[build.schema]
plugin = "wizzy_schema"
inputs = ["schema/*.json"]
outputs = ["src/records.wzi"]
```

```toml
[plugin]
entry = "main"
reads = "inputs"
writes = "outputs"
environment = []
tools = []
network = false
native_compiler = false
determinism = "reproducible"
```

`[build.<step>]` belongs to the root package and `[plugin]` to the plugin. A build table in a dependency is
`root-only-table`, a `[plugin]` that no step of the root names is `unnamed-plugin`, and a step that names a
package without a `[plugin]`, with dependencies, or without `src/main.wzi` is `not-a-plugin`. Both tables are closed.
A step's `plugin` is a key of `[dependencies]`. `inputs` are relative paths whose last name may hold `*`, and
`outputs` are relative paths without it. Neither names `.wzi/`, no input pattern of a step matches one of its
outputs, `wzi.toml` and `wzi.lock` are never outputs (the three names are compared without regard to ASCII case),
two steps never share an output (`duplicate-output`), and no step's input pattern matches another step's output
(`output-is-input`): a step reads files the project holds. A step that builds
native libraries adds `libraries = { libzstd = "native/libzstd.so" }`: each key names a library a
[binding](15-foreign-boundaries.md) loads, each value is one of the step's `outputs`, and its plugin declares
`native_compiler = true` or the step is `undeclared-native-compiler`. `entry`, `reads` and
`writes` take the one value shown: a plugin runs the `main` module and reads and writes only what its step
declares. `environment` lists variable names, `tools` bare executable names, `network` and `native_compiler` are
booleans, and `determinism` is `reproducible` or `tool_dependent`. A plugin has no dependencies of its own and
imports only `std`.

**The allowance is derived** from the declaration: `fs.read` and `fs.write` always, `env` when `environment` is
nonempty, `process:<tool>` for each of `tools` (the plugin may start those executables, compared as written, and no
others), and `net` when `network` is true. A child's relative working directory is a directory of the staging directory. `Allowance::parse` and
`Launch::authorize` check it before `main`, so a plugin that uses more is `undeclared-effect`, naming the effect,
and a declaration that implies an effect this toolchain lacks is refused the same way. **Path scope is enforced
per path:** both file grants are bound to the staging directory, a fresh directory under `.wzi/stage/` that holds
a copy of the files the inputs name and the empty directories of the declared outputs. The plugin reads and writes there through
`fs.read_write(caps, ".")` and sees nothing else. After the run, a file the plugin wrote that `outputs` do not
declare, or an input it changed, is `error[undeclared-output]`, and a declared output it did not write is
`missing-output`. A nonzero exit, a panic, a resource limit (each `plugin-failed`) or a cancelled request
(`compiler-cancelled`) discards the stage whole, so no partial product becomes a cache entry.

A verified output set lives in `.wzi/cache/build/<key>/`, where `key = sha256(plugin tree, inputs digest, tool
sha256s, environment values, toolchain, declared outputs)`. `wzi audit --trust` runs the root's steps, places each
step's outputs at their declared paths, and records one `[[trust]]` row per step in `wzi.lock`, replacing the file
whole. A `reproducible` plugin runs twice and the output digests must match, or the step is
`error[nonreproducible-plugin]`; a `tool_dependent` plugin runs once, and its tools' digests are in the row. A step
runs nothing when the lock already holds a row for the same plugin, inputs and tools and the cache entry hashes
to that row's `outputs`; any other entry is replaced by a run. A declared tool `PATH` does not hold is
`tool-not-found`, and one larger than 256 MiB is `tool-too-large`.

```toml
[[trust]]
step = "schema"
plugin = "wizzy_schema@0.1.0"
artifact = "01572f94e301405ddd760ae2fdb1b00b695b56fe485fba137292a7eb7df50b1e"
inputs = "7d2c4e0a91b8f3d65a2c0e17b94d8f6a35c1e2b07d9a48f6c3e5b1a02d7f9c68"
tools = []
outputs = "3f9a0c1d2b4e5f60718293a4b5c6d7e8f90a1b2c3d4e5f60718293a4b5c6d7e8"
```

A step that declares `libraries` adds one `[[library]]` row for each, after the `[[trust]]` rows and ordered by
step, name and target:

```toml
[[library]]
step = "zstd"
library = "libzstd"
triple = "x86_64-linux"
sha256 = "9f2c...e1"
path = "native/libzstd.so"
```

A row holds the target the plugin ran on, the sha256 of the file and its project-relative path.
`wzi run` hands these to the launch, where a binding's library is opened only if its bytes hash to the row
([chapter 15](15-foreign-boundaries.md#calling-a-binding)); a row the file no longer matches is `missing-trust`.

`artifact` is the plugin's tree digest, `inputs` the tree digest of the files the patterns name, `tools` the
`name:sha256` of each declared tool as `PATH` resolves it, and `outputs` the tree digest of the output files. Every
command that loads the project refuses with `error[missing-trust]` unless each step has a row that still matches its
plugin, inputs, tools and the output files in the tree; there is no policy key and no flag that waives it. A
`[[trust]]` row for a step the root's `wzi.toml` does not declare, and the `[[library]]` rows under it, are
`error[lockfile-stale]` naming the step: no reviewed plugin produced what they name, and the lock writers drop
them ([ADR-0223](../decisions/0223-eight-corrections-close-the-security-audit.md)). **A
declared tool is an external child that inherits host authority:** the row pins its sha256 and nothing else
confines it, and `wzi audit --trust` prints `warning[unconfined-tool]` for each tool a step ran. The lock's `plugins` fact for the plugin's package lists what the plugin declares, so the install diff
shows a plugin that gains a tool.

## Resolution

A dependency's identity is `(registry, name, major)`. The resolver takes, for each identity, the
greatest minimum reachable from the root package ([Cox's minimal version selection][cox]):

1. Start with the root package's requirements.
2. Reach every version any requirement names, superseded ones included, and add the requirements
   of each, read from that version's own `wzi.toml`.
3. Stop when no new version is reached, and keep the greatest version reached for each identity.

Reaching only grows, so the result is the least fixpoint and does not depend on the order of requirements
or of the index. A requirement is read from a reached version even when a greater one is chosen: with
`root` requiring `a 1.0` and `d 1.0`, `a 1.0` requiring `b 1.0`, `b 1.0` requiring `d 1.1`, and `d 1.1`
requiring `a 1.1`, the selection is `a 1.1`, `b 1.0`, `d 1.1`. Versions are totally ordered within a
major, and the resolver never chooses a version no requirement names. There are no features and no solver.

The build list is the selection restricted to the packages the program can name: those reachable from the
root through the chosen versions' own requirements. A package held only by a superseded version's
requirement is not fetched, judged or locked.

Only the build list is fetched, judged and cached. A superseded version is read for its requirements
alone (it is read as its `wzi.toml` only, not its tree, and that file must hash to the `manifest` digest of its index row, else `manifest-mismatch`), is never cached, and is not refused for being yanked; a reached version the registry does not
hold contributes no requirements, and is `unknown-version` only if it is chosen. A selection that
holds more packages in its build list than the `modules` program limit allows, or that costs more than the request's
budget, is a typed stop under [ADR-0177](../decisions/0177-three-kinds-of-compiler-limit.md).

| Refusal | When |
| --- | --- |
| `unknown-version` | A chosen requirement names a version the registry does not hold |
| `yanked-version` | The selection would introduce a yanked version. A version already in `wzi.lock` still builds |
| `unknown-registry` | A dependency names a registry the root's `[registries]` lacks |
| `dependency-cycle` | Packages depend on each other, named in order |
| `self-dependency` | A package depends on itself, or the root package is also a dependency |
| `dependency-shadows-module` | A package has a module with the name of one of its dependencies |
| `package-identity-mismatch` | An artifact's `wzi.toml` is not the name and version that asked for it |
| `confusable-name` | Two packages of one build read alike |
| `compiler-program-limit` | The build list exceeds the program limits of [chapter 9](09-modules.md) |

Two majors of one package are two packages and coexist in a build, each under the packages that depend on
it: a package that names a dependency twice at different majors is `two-majors-in-one-importer`.

[cox]: https://research.swtch.com/vgo-mvs

## The lockfile

`wzi.lock` is written by one emitter with a fixed key order, so equal resolutions are equal
bytes:

```toml
lock = "wizzy.lock-v1"
toolchain = { version = "0.3.0" }
root = { name = "inventory" }

[[package]]
name = "mathx"
version = "1.1.0"
source = "registry:main"
tree = "01572f94e301405ddd760ae2fdb1b00b695b56fe485fba137292a7eb7df50b1e"
dependencies = ["textutil@1.2.0"]
authority = { declared = ["io"], inferred = ["io"] }
native = []
plugins = []

[[acknowledgment]]
package = "mathx"
version = "1.1.0"
fact = "inferred"
digest = "7d2c4e0a91b8f3d65a2c0e17b94d8f6a35c1e2b07d9a48f6c3e5b1a02d7f9c68"
```

Rows are ordered by name, major and source. A `source` is `registry:<name>` or `path:<directory>`.
The lock lists every package of the graph, whatever the host, so the graph does not depend on it.
`dependencies` names the locked packages a package imports, as `name@version`, and a command that loads
the lock refuses it (`lockfile-stale`) when they are not the ones the package file says. `authority`,
`native` and `plugins` record the facts of [The install diff](#the-install-diff): the effects the package's
`pub` functions declare and infer, the foreign declarations it makes, and its build steps. A package that
declares a component and ships the artifact under `src/` also records
`components = ["formatter.wasm:<sha256>"]`, one `artifact:sha256` for each, sorted; `wzi run` and `wzi test` hand
the launch these digests and read each artifact from the package's cache directory
([chapter 15](15-foreign-boundaries.md#instantiating-a-component)).
`yanked = true` marks a locked version its registry has since yanked. A package verified under a pinned
registry key also records `provenance = { registry = "ed25519:...", publisher = "ed25519:...", signature = "ed25519:..." }`.
Rows of `[[acknowledgment]]` follow the packages, ordered by package, version, fact and digest. Rows of
`[[trust]]` follow, ordered by step, and then rows of `[[library]]` ([Build plugins](#build-plugins)).

Every command that loads a project checks the lock against `wzi.toml` using only the locked
artifacts: it reads the package file of each locked package, and refuses unless the root's requirements
and every locked package's requirements are all met by the lock and every locked package is reachable
from the root through them, and the lock names this package as its root. It also recomputes, from each locked package's verified tree, the
facts its sources and package file determine, `native`, `components` and `plugins`, and refuses a row that records
others. A mismatch is `error[lockfile-stale]`, naming the disagreement and the
fix, `wzi update`. The `declared` and `inferred` facts need the checker and are `wzi audit`'s to recompute. A lock
with no `wzi.toml` beside it is read by nothing. The check does not replay the resolution, so it reads no version the lock does not
pin, and it does not require a pin to equal the greatest requirement on it: a superseded version's
requirement can raise a pin, and no superseded version is locked. A cached file that does not hash to its name is `artifact-mismatch`. A package with no dependencies
needs no lock. A lock that exists must hold up. `wzi add`, `wzi update`, `wzi audit --acknowledge` and `wzi audit --trust` are
the only commands that write it, each by replacing the file whole, so a call that stops leaves the old lock. `wzi add` of a name that is already a path dependency is `dependency-form-conflict`, naming
both forms, and edits nothing.

The lock records the toolchain that wrote it, and the program identity includes the running toolchain.
Neither makes a lock stale: an upgraded toolchain builds from a full cache without the registry. The
toolchain string is the `wizc` crate version, which names a release and not a build. The minimum a package
needs is the `toolchain` its package file names, not the lock's record.

## The install diff

`wzi add` and `wzi update` ask one question before they write the lock: what do the six facts of every
package change? The facts are, per package:

1. **declared**: the effects its `pub` functions' `uses` clauses declare.
2. **inferred**: the effects the compiler infers its `pub` functions can exercise (the `package` category of
   the authority manifest, [chapter 13](13-effects.md)).
3. **native**: the [evidence class](../decisions/0197-evidence-is-a-set-a-wrapper-cannot-shrink.md) of each
   `binding` and `component` it declares, with its name and the library or artifact it loads, as
   `trusted-native binding zstd libzstd`, so a package that swaps the library it loads changes the fact.
4. **build**: its build steps.
5. **provenance**: the registry or path it came from, and, under a pinned registry key, that key and the
   publisher's.
6. **artifacts**: its tree digest.

Facts 1 to 3 are read from the checked program with the whole build list loaded. A `pub` function that
reaches code that does not resolve has no known authority, and the install is `unassessable-authority`. A first install of a package shows all six;
an upgrade shows only the facts that changed, with what was added (`+`) and removed (`-`), and an install that
changes none says so. Every package is attributed by the path from a direct dependency
(`required by: inventory -> alpha -> beta`), and the output closes with the sentence "unchanged permissions
never imply benign behavior", beside facts 5 and 6.

`[policy]` in the root `wzi.toml` gives each of `declared`, `inferred`, `native`, `provenance` and
`artifacts` a disposition. `allow` applies the change, `warn` also prints `WARN` beside it, and `deny`
refuses it. The defaults are `warn` for the first four and `allow` for `artifacts`; `deny` is a project's
choice. A change that only removes from a fact is a narrowing and is always `allow`. Build steps have no key:
code that runs during a build needs a trust row, which no policy can stand in for.

A refused change is accepted by an `[[acknowledgment]]` row: the package, the version, the fact, and the
SHA-256 `digest` of that fact as it stands for that version (`wizzy.fact-v1`, the package, version, fact name
and the sorted values). A fact that changes has a new digest, so its old row stops matching and is dropped at
the next lock write. `wzi add` or `wzi update` that meets a refused change prints the diff and then:

- asks `acknowledge <package> <version> <fact>? [y/N]` for each, only when stdin is a terminal and
  `--non-interactive` is absent, and records the `y` answers in the lock it writes;
- otherwise exits 1 with `policy-denied`, listing `wzi audit --acknowledge <package@version> <fact> <digest>`
  for each change, and writes nothing, including `wzi.toml`.

No terminal and `--non-interactive` are the same path, there is no flag or environment variable that accepts
a change for you, and a CI run never prompts.

`wzi audit` prints the same report for the whole lock, as a first install would show it, and exits 1 under the
same condition. It recomputes the facts of every locked package and refuses a lock that records others
(`lockfile-stale`), lists the locked versions marked `yanked`, and prints the program identity; `--json` prints
the same as data. `wzi audit --acknowledge <package@version> <fact> <digest>` adds a row: `invalid-acknowledgment`
for a malformed argument or a fact with no policy key, `acknowledgment-mismatch` when the lock holds that version
with another digest.

## The directory registry

The protocol is `wizzy.registry-v1`. A registry is a directory:

```text
registry.toml                       protocol = "wizzy.registry-v1"
index/<name>/versions.toml          [[version]] rows: version, tree, manifest, yanked, publisher, signature
index/<name>/owners.toml            signature, and [[owner]] rows: publisher, since
artifacts/<tree-digest>/            the package directory itself
```

`manifest` is the SHA-256 of the release's `wzi.toml`, which `wzi publish` always writes; a registry that pins no key
may list a row without it, and then a lone `wzi.toml` is not checked. Every read of a `wzi.toml` without its tree,
from the registry or the cache, must hash to the row's `manifest`. `publisher`, `signature` and `owners.toml` exist
only for signed releases. A row holds only these keys. A missing `versions.toml` means no releases; one that
lists no row is a damaged index and is `invalid-registry`.

`wzi publish --registry <dir>` reads the package as a dependency (a path dependency or a
`[registries]` table is refused), writes `artifacts/<tree-digest>/` whole, and writes the index
last. The filesystem must support installing a complete directory atomically while preserving
any existing destination. On Linux this requires `renameat2(RENAME_NOREPLACE)` support.
An unavailable operation is `cannot-write`, with an explanation of the filesystem requirement.
A publish that stops earlier leaves no row an index consumer could read, and publishing
the same contents again changes nothing. Different contents for a published version are
`version-exists`, and a name that reads like one the registry holds, or is one edit from it, is `confusable-name`.
`wzi yank` sets or clears a row's `yanked` flag, after checking the name as a package name. A yank
stops new resolutions from choosing the version and does not remove its artifact.

Publish and yank each hold one exclusive lock on the whole registry while they check it and rewrite it:
a file `registry.lock` created with `create_new` and removed when the writer finishes or stops, holding
the holder's process id and start time. A writer that finds it waits for one second and then stops with
`registry-busy`, naming the file and the holder. A denial that outlasts the removal of a lock on Windows,
with no lock listed, is `cannot-write`. Each writer stages the index in a file of its own, so concurrent
publishes keep every row, and two names that read alike cannot both land.

A publish makes every refusal (`version-exists`, `confusable-name`, `mislabelled-version`, an invalid package, a signing refusal) before
it writes anything: it then places the artifact, then any new owner list, and writes the version row last,
creating the entry's directory with it. A refused publish leaves the registry as it was, and a publish that stops
leaves no row naming a tree the registry lacks.

### A release is held to the one before it

`wzi publish` compares the public interface of the new release with that of the release before it, the greatest
version below its own that the registry lists, and refuses a version smaller than the difference needs
([ADR-0034](../decisions/0034-effect-versioning.md),
[ADR-0193](../decisions/0193-interface-queries-carry-every-public-clause.md)):

```text
error[mislabelled-version]: 1.2.4 over 1.2.3 widens a public clause
  pub fn load: uses fs.read -> uses fs.read, net     clause-breaking{effect}
  required: a new major version (2.0.0)
  certificate: this diff cannot perform effects outside {fs.read, net}, and one public signature changed
```

A widened `uses` ceiling or a broken signature needs a new major, `0.x` included. Changing
the effective external name of a field or labeled enum payload in a public transparent type
breaks its serialized interface and needs a new major ([chapter 3](03-types.md)). A new public item needs a new
minor; anything else is a patch. The cases at the edges:

- With no version below it, a release has nothing to be held to. That is a first release, or one older than every
  release listed.
- A new major satisfies every difference, so nothing is compared and neither release has to check.
- A yanked release still counts as the one before. A lock that names it still builds and moves from it to the next,
  and a yank can be undone.
- A release on an older line, `1.2.5` after `1.3.0` and `2.0.0`, is compared with `1.2.4`. The later releases were
  compared when they were published and are not compared again.
- Each release is read at its own language level, with its requirements resolved in the registry it is published
  to, whichever registry its package file names, and with yanked versions allowed: nothing is installed.
- When either release cannot be read this way, because it has error diagnostics, a language level this toolchain
  does not read, or a requirement this registry lacks, the difference is unknown and the publish is refused as
  `incomparable-release`. Only a new major can follow. A published package file names a requirement's registry but
  not where that registry is, because `[registries]` belongs to a root package. So a requirement held only in
  another registry is one this registry lacks, and the refusal says to publish it here first.
- Publishing the same contents again under a listed version changes nothing and compares nothing.

The comparison runs before the registry lock is taken, because no lock is held across compiler work. Under the lock
the publish commits only while the registry still lists what the comparison read. Otherwise it starts again from
the new index, compares again when another release is now the one before it, and stops with `registry-busy` after
100 attempts.

A behaviour change that leaves the interface alone passes, and no version number says otherwise.

## Integrity and provenance

A release is identified by its tree digest and, when signed, attested by an Ed25519 detached signature
([ADR-0192](../decisions/0192-package-integrity-is-identity-signature-and-drill.md)). A key is
`ed25519:` and the base64 of 32 bytes, a signature the same of 64.

- The **publisher** signs `name\0version\0tree\0manifest` with its key, `manifest` being the digest of the release's
  `wzi.toml`, which covers the requirements of a version whose tree is never fetched. A row of `versions.toml` carries the `publisher` key and the
  `signature`, both or neither.
- `owners.toml` lists, in order of `since`, the publisher key answerable for a package from each version on: a
  release belongs to the last row whose `since` is not above its version. Its `signature` is the **registry** key's
  over `wizzy.owners-v1`, the name, and the rows. Who may publish a name is therefore signed by the registry, and a
  transfer is a new row.
- A consumer pins the registry key in `[registries]`. With a pin, `owners.toml` must verify under it
  (`owners-missing`, `owners-signature-invalid`), each release must be signed (`unsigned-release`) by the key the owner
  list names for it (`publisher-not-owner`), the row must carry its `manifest` (`manifest-digest-missing`), and the
  signature must verify for the tree and the manifest (`signature-invalid`). Without
  a pin nothing is verified and the lock records no provenance.
- The lock records `(registry key, publisher key, signature)` beside the tree digest, which with the index record the
  signature signs is the provenance of the package. Every command that loads the project checks that the lock's
  registry key is the pinned one and that the signature still verifies for the locked tree and its `wzi.toml`, offline
  (`lockfile-stale`, `signature-invalid`). No SLSA or OIDC property is claimed: a signature says who published, and
  nothing here says the publisher published the right thing, which is why the diff shows the publisher and the tree
  of every change.
- `wzi publish --key <file>` signs with the publisher seed in the file (`ed25519-seed:` and the base64 of 32 bytes).
  The publisher must already own the version in `owners.toml`; otherwise the registry key lists it with
  `--registry-key <file>`, which signs the new owner row after verifying the old list (`owner-not-listed`,
  `registry-key-mismatch`, `owner-order`). A key file that does not read is `invalid-key`, and its text is never printed.
  A package that has an `owners.toml` takes signed releases only: `wzi publish` without `--key` is `unsigned-release`
  and writes nothing.

The root `[policy]` keys bound a graph. Each is checked wherever a lock is made or loaded, against facts
recomputed from the resolved, verified sources, never against the text of a lock row
([ADR-0223](../decisions/0223-eight-corrections-close-the-security-audit.md)):

| Key | Values | Refusal | What is read |
| --- | --- | --- | --- |
| `require_provenance` | `any` (default), `signed` | `provenance-required` | each registry package has provenance under a pinned key; a path dependency is the root's own tree and is exempt |
| `max_evidence` | `checked`, `component-enforced`, `trusted-native`, `opaque-native` (default) | `evidence-exceeds-policy` | the evidence class of each `binding` and `component` a package's `src/` declares, read from the sources at every load |
| `build_from_source` | `true`, `false` (default) | `prebuilt-artifact` | each registry package holds only `wzi.toml` and `.wzi` files under `src/` |

`max_evidence` bounds a package that declares a `binding` or `component`, and `build_from_source` refuses a registry
package that ships a prebuilt library: a native package ships the binding as `.wzi` source, and the consumer builds
the library from sources in its own tree with a [build plugin](#build-plugins).

`wzi add` of a name not yet required warns, on standard error, of each name its registry holds that reads like it or is
one edit from it (`warning[near-name]`). An edit is an insertion, a deletion, a substitution or a swap of neighbouring
letters, and counts only between names of at least four letters; this is the rule `wzi publish` refuses under too. When
the policy refuses the install, the warnings are printed with the diff. A yank never introduces a version and a locked version still builds; a tree that does not hash to the lock is
`artifact-mismatch` wherever it is served from.

## Tree digests and the cache

A package's **tree** is its `wzi.toml` and every file under its `src/`, and nothing else: not `.git/`,
`target/`, `tests/`, `.env`, `.wzi/` or `wzi.lock`, whatever else the directory holds. One tree is what a
tree digest covers, what `wzi publish` writes, what a path dependency is read as, what the cache holds,
and what the program identity hashes of the root package.

An artifact's identity is its **tree digest**: the SHA-256 of the listing, sorted by path, of
`path\0sha256(content)\n` for every file of the tree, with `/` separators and the digests in lowercase
hexadecimal. A symlink anywhere in the tree is `symlink-in-package`. A tree of more than 4,096 files,
16,384 files and directories together, or 64 MiB is `program-limit`, and a file is checked against that limit before it is read.

A path of a tree is portable on every supported host or the tree is `invalid-package-path`, at
publish and whenever an artifact is read. The rule is closed. A name has no control character and none of
`\ : < > " | ? *`, does not end in `.` or a space, and its part before the first `.` is not `CON`, `PRN`,
`AUX`, `NUL`, `COM1` to `COM9` or `LPT1` to `LPT9` in any case. Two paths of a tree never differ only in
case. The refusal shows the path with every character that would not show escaped as `\u{hex}`: a
control character (`\t`, `\r`, `\n` and `\0` keep their short forms), U+00AD, and every character to
which `std.unicode.width` gives no column, which covers zero-width spaces and joiners, U+FEFF and
combining marks; `"`, `'` and `\` take a backslash.

The cache is `<project>/.wzi/cache/<tree-digest>/`. An entry is written beside its final name and
moved into place whole, so a stopped request leaves no entry. Loading a project re-hashes each cached
tree it uses. Without `--offline` a command first copies the locked artifacts the cache lacks from
their registries, verifying each; with `--offline` a miss is `error[not-cached]` and no registry is
read, and that includes `wzi add` and `wzi update`, which read the index. A build from an empty cache with
its registry present, and a build from a full cache with the registry gone, give the same program.

A lock's tree digest is the identity of what it pins. Loading never reads a registry, so it trusts the
digest. Before a command runs, the fetch step reads each registry that is reachable and refuses with
`artifact-mismatch` when its index names a different tree for a pinned version; a registry or an index row
that is absent leaves the digest as the identity.

## The package graph

A module of the root package is named by its file. A module of a dependency is named
`<package>.<file>`, where `<package>` is the package's name, or `<name>@<major>` when the build holds
more than one major of it, and only the dependency's `src/`, as its tree digest covered it, is loaded: the
loader reads the bytes that were hashed and never the disk again. The scope of a package is its own
label and the label of each dependency it declares. An import resolves in this order:

1. `import std.<module>` names the standard library.
2. `import <module>` names a module of this package.
3. `import <dependency>.<module>` names a module of a dependency this package's file declares, at the
   version this package requires.
4. Anything else is `unknown-module`, a diagnostic of the checker on that import. A dependency this
   package does not declare is reported there, naming the package, even when another package declared
   it, and every such import is reported, in a project the editor holds as in one it builds.

`duplicate-module` is checked within each package. A conformance belongs to the package that
declares its type or its interface ([chapter 10](10-traits.md#interfaces)): a package that declares
neither is `foreign-conformance`, whichever other package does. The program limits of
[chapter 9](09-modules.md) count the modules and import edges of every package of the graph,
in program order.

A dependency active on the host is one reached by edges whose `targets` are empty or name the
host. The lock holds the union.

At the package boundary an exported function of a dependency that reaches ambient authority
declares `ambient` in its ceiling or takes a capability instead; otherwise it is
`ambient-across-boundary` ([chapter 13](13-effects.md#ambient-authority-stops-at-a-package-boundary)),
and `ambient` is both a provenance in inferred summaries and a marker effect an exported
function may declare. A conformance implementation is exported when its type and interface
are public ([ADR-0246](../decisions/0246-an-exported-conformance-is-an-authority-boundary.md)).

## Program identity

`wzi capabilities --json` reports a `dependencies` section for a package project: the
toolchain, the root package with its level and the toolchain it pins, each active package with its
version, level, source and tree digest, and
an `identity`, the SHA-256 of the toolchain, the root package's tree, the lock's bytes, and the
tree of each active package. The identity is the same on every host and on a clean rebuild, and
it changes when any of its inputs does.

## What this chapter does not decide

Git sources, network registries and features are not decided. A plugin that
declares `network = true` runs only where this toolchain has the effect the declaration implies.
