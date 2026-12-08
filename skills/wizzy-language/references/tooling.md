# Tooling, queries and authority

Use the project's pinned `wzi` when it declares one, otherwise `wzi` on `PATH`. Outputs
below are from `wzi 0.3.0`; long arrays are cut with `…`.

## Repair

`wzi check --deny-warnings` prints each diagnostic at a one-based `file:line:column` and
exits 1 on any of them. `wzi check --format json` gives the same as data: zero-based
`start` and `end`, the code, and `fixits` with their exact edits.

```text
$ wzi check nouses.wzi
error[missing-effect]: `main` uses io but its signature does not say so
 --> nouses.wzi:1:1
1 | fn main() {
  | ^^^^^^^^^^^
  = help: write `uses io`: `wzi fix` does this for you
$ wzi check --format json nouses.wzi
[{"file":"nouses.wzi","start":{"line":0,"column":0},"end":{"line":2,"column":1},
  "code":"missing-effect","severity":"error","message":"`main` uses io but its signature does not say so",
  "fixits":[{"message":"write `uses io`: `wzi fix` does this for you",
    "edits":[{"span":{"start":9,"end":9},"replacement":" uses io"}],"applicability":"machine_applicable"}], …}]
```

- `wzi explain <code>` prints the long form of any code.
- `wzi fix` writes the machine-applicable fixes, above all `uses` clauses, into the root
  package; read the change afterwards. `wzi fix --check` changes nothing, prints only the
  files it would change (`1 file would be fixed`, then `nouses.wzi`) and exits 1; the edits
  themselves are the `fixits` above.
- A typed hole `???` is a warning that names the type it needs. While a function holds one,
  its own missing effects are not reported: fill every hole, then check again.
- Fix warnings rather than suppress them. A type that fits a hole is not an authority that
  fits: check a candidate against the effects and ownership around it.

## Asking the compiler

Position queries have no command of their own: ask `wzi serve` or `wzi mcp`. Ask when an
approach has failed twice, or before guessing what a value offers. `wzi serve` reads one
JSON request per line on standard input and answers one line each; its first output line
lists every query with its parameters. Send `open` first. Positions are zero-based line
and column (the column counts Unicode characters), so what `wzi check` shows as `7:24` is
`"line":6,"column":23`.

With this `main.wzi` (line numbers zero-based):

```text
 0 fn label(count: Int) -> String {
 1     "{count} items"
 2 }
 3
 4 fn main() uses io {
 5     let words = ["b", "a"]
 6     let text: String = ???
 7     scope {
 8         let task = spawn label(words.len())
 9         print(task.join())
10     }
11     print(text)
12 }
```

these requests, one per line on standard input of `wzi serve` run in its directory:

```json
{"id":1,"method":"open","params":{"file":"main.wzi"}}
{"id":2,"method":"members","params":{"file":"main.wzi","line":9,"column":19}}
{"id":3,"method":"expectedType","params":{"file":"main.wzi","line":6,"column":23}}
{"id":4,"method":"fits","params":{"file":"main.wzi","line":6,"column":23}}
{"id":5,"method":"diagnostics","params":{}}
```

answer, after the schema line:

```json
{"id":1,"ok":true,"result":{"files":["main.wzi"]}}
{"id":2,"ok":true,"result":[{"name":"join","kind":"builtin","ty":"fn(Task<T>) -> T","assignable":false,"required":[],"callable":{"behavior":["suspend"], …},"declared_at":null}]}
{"id":3,"ok":true,"result":{"expected_type":"String"}}
{"id":4,"ok":true,"result":{"at":{…},"expected":"String","allowed_effects":["io"],"in_scope":[…],"fits":[{"text":"inner(_)","ty":"fn(Desc<T>) -> T", …},{"text":"label(_)","kind":"refine","ty":"fn(Int) -> String", …}, …]}}
{"id":5,"ok":true,"result":[{"file":"main.wzi","start":{"line":6,"column":23},"end":{"line":6,"column":26},"code":"hole","severity":"warning","message":"`???` here is String", …}]}
```

`members` at the character after `task.` answers what can follow it: a `Task` offers only
`join`. `fits` ranks candidates but does not yet put the program's own functions first;
read the whole list. The other queries take the same `file`, `line` and `column`:
`typeAt`, `hover`, `definition`, `symbols`, `allowedEffects` (the enclosing `uses`),
`contextFor`, and `prefixTypability`, which also needs the open revision. `holes` and
`diagnostics` take no parameters; `edit` replaces a file's text and re-checks without a
restart.

`wzi mcp --root <dir>` serves the same queries as MCP tools and refuses any path outside
the root. Call the `open` tool first; before it, every tool answers with `isError: true`
and the message ``no program is open: call `open` first``.

```json
{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"open","arguments":{"file":"main.wzi"}}}
{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"members","arguments":{"file":"main.wzi","line":9,"column":19}}}
```

The answer's `structuredContent` holds the same result as `wzi serve`'s.

## Authority

Before running a program:

```text
$ wzi check --deny-warnings cap.wzi
cap.wzi: ok
$ wzi effects cap.wzi
cap
  main: inferred: fs.read, io (declared ceiling: fs.read, io)
```

`wzi effects` lists what each function may do. `wzi capabilities` adds the public API and
tests, but today it also lists the whole prelude as the program's API; read `wzi effects`
until that is fixed.

Compare every newly inferred effect with what the user asked for, and ask before adding
filesystem, environment, network, process or other host authority. `--allow` and
`--deny-all` shrink what a launch grants; they are not an operating-system sandbox. A
relative `--allow fs.read:data` and a relative path given to `fs.read_only` both resolve
from the directory `wzi run` starts in. Respect moves, `inout` and cleanup: never replace
an ownership diagnostic with shared state or an undeclared host action.

## Versions

A release archive carries `references/metadata.json` with its toolchain, language levels
and source commit, and `references/language-<level>.md` for a previous level it bundles.
The repository copy tracks the head, whose toolchain `wzi --version` names.
