# Ask the compiler

`wzi query --help` lists questions about saved source. A position query takes `--file`,
`--line` and `--column`, as shown by `wzi check` in human mode. A column counts Unicode
scalar values. The JSON answer uses zero-based positions, like `wzi check --format json`.

| Question | Where to ask |
| --- | --- |
| `members` | After a dot, for available fields, variants or calls |
| `hover`, `typeAt`, `definition` | On an expression or name, for its type or declaration |
| `expectedType` | On a hole or expression, for the type a replacement needs |
| `fits`, `contextFor` | At a gap, for candidates, allowed effects and, with `contextFor`, declarations |
| `holes` | In a project or with `--file` for an entry and its imports, for all `???` and their fits |

## Fill a hole

Replace `words.len()` in the [quickstart](../SKILL.md) with `???`. From the directory
containing that `main.wzi`, `wzi check --deny-warnings main.wzi` reports `warning[hole]`
at `main.wzi:2:5` and exits 1. Ask for the required type there:

```sh
wzi query expectedType --file main.wzi --line 2 --column 5
```

```json
{"expected_type":"Int"}
```

For ranked candidates without the full scope, run
`wzi query fits --brief --file main.wzi --line 2 --column 5`. To find every gap in
the project, run `wzi query holes --brief`.

Replace the hole with `words.` and ask `wzi query members --file main.wzi --line 2 --column 11`.
One answer is `len`. Complete the call as `words.len()` and run
`wzi check --deny-warnings main.wzi` to see `main.wzi: ok`. Run `wzi test main.wzi` to
verify the behavior.

`--file` opens that file and its imports. Add `--root DIR` to open a whole project.
When both are given, `--file` still resolves from the working directory. `wzi query`
reads local files and cached packages. Use `wzi explain <code>` for diagnostic details.
Read `fixits` from `wzi check --format json` before applying a repair. Its `span` fields
are byte offsets. `wzi fix --check` shows which files would change without writing.

## Reuse an open program

For multiple questions or unsaved text, run `wzi serve` from the source directory.
It prints a catalogue first, then answers one JSON request per line. `open` takes
either a `file` or a project `root`. `edit` replaces the compiler's in-memory text.
For the hole above, the two requests and the second answer are:

```jsonl
{"id":1,"method":"open","params":{"file":"main.wzi"}}
{"id":2,"method":"expectedType","params":{"file":"main.wzi","line":1,"column":4}}
```

```json
{"id":2,"ok":true,"result":{"expected_type":"Int"}}
```

## Use MCP to ask the same questions

Set the MCP server command to `wzi mcp --root <dir>` to confine source reads to the
chosen directory. Load `wizzy://skill/SKILL.md` for the quickstart or list the skill files
with `resources/list`. Tool schemas from `tools/list` describe the required arguments.

Call `open` with `file: "main.wzi"` or a project `root`, then call `expectedType` with
`file: "main.wzi"`, `line: 1`, and `column: 4`. These coordinates are zero-based, as
in `wzi serve`. For MCP `2026-07-28`, pass the `workspace` handle returned by `open` to
each source query and release it with `closeWorkspace`. For legacy MCP, the host
initializes the connection and later queries use the open program. Read results in
`structuredContent`; legacy MCP wraps array results under its `result` field.

## Review authority

Run `wzi effects` or `wzi capabilities` before running code with host effects. Check newly
inferred authority against the task. A fix that adds a `uses` clause can widen the public
ceiling, even if its edit is machine-applicable. A typed hole can temporarily suppress its
function's missing-effect diagnostic. Fill every hole and check again.

`--allow` and `--deny-all` shrink the runtime grants given to a program or test. Relative
filesystem grants and paths resolve from the directory the command starts in.
