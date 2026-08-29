# Design: Tooling — The `wzi` CLI

One binary, batteries included. Tooling is a language feature: the formatter, test
runner, and doc generator ship with v0.1, not "eventually".

## v0.1 commands

| Command | Does |
| --- | --- |
| `wzi new <name>` | Scaffold `wzi.toml` + `src/main.wzi` + `tests/` |
| `wzi run [file]` | Type-check and execute (tree-walking interpreter) |
| `wzi check` | Type-check only; structured diagnostics |
| `wzi test` | Run every `test "..."` block; structured results. `--filter <text>` runs the ones whose name contains it, and a filter nothing matches is a failure rather than a clean run of no tests |
| `wzi fmt` | Canonical formatting, idempotent, zero config |

`wzi fmt` has **no options**: one canonical style (the style of this repo's examples).
Bikeshedding is spent once, here, never again.

## v0.2 commands

| Command | Does |
| --- | --- |
| `wzi fix` | Apply compiler fix-its and semantic canonical-name migrations as one project transaction. **Shipped.** |
| `wzi effects [path]` | Effect tree of a module/function. **Shipped.** |
| `wzi explain <code>` | Long-form explanation + examples for a diagnostic. **Shipped.** |
| `wzi serve` | The query service over stdio: one JSON object per line. **Shipped.** |
| `wzi lsp` | The Language Server Protocol, over the same queries. **Shipped.** |
| `wzi mcp` | The Model Context Protocol, over the same queries. **Shipped.** |
| `wzi doc` | Render the `///` docs of a program's `pub` items to one self-contained HTML page — `--private` for the rest too, `--json` for the same items as data. **Shipped.** |
| `wzi repl` | Interactive session on the VM. **Shipped.** A name written again takes the name over, and what held it keeps its value under a fresh one — the session's one rule of its own, and the reason `:source` stays a file that does what the session did. |
| `wzi merge` | The semantic merge driver for `uses` clauses (rule 4 below). **Shipped.** |

The REPL persists `main`'s logical local values, not bytecode temporaries or the reference
cells an execution happens to need. Every accepted entry checks the accumulated file again,
hydrates those values into the new frame layout, runs only the new instruction suffix, and
commits a new logical snapshot only when the entry returns. A later non-escaping closure can
therefore turn an older local into a shared cell without changing or replaying its value, and
a panic cannot leak assignments through that cell. `Task` and `Channel` values keep their
language-level identity across entries; effects already performed through an identity (like
printed output) are observable effects, not state the prompt pretends to roll back. Saving
`:source` removes the incremental boundary, and that file remains in the ordinary
tree-walker/VM differential gate. A persisted closure names its source owner and ordinal, not
an arena expression index or dense bytecode body index: appending a declaration may renumber
both compiler representations without changing which closure value the session already holds.
A persisted named function uses the same stable module-and-source-item identity. Dense `FnId`s
remain an internal property of each checked batch and are resolved only when the value is called;
in particular, inserting a declaration before generated `main` cannot retarget an older `main`
value to that declaration.

## v0.3 commands

| Command | Does |
| --- | --- |
| `wzi build [--wasm]` | Ahead-of-time artifacts (bytecode image; Wasm module) |
| `wzi capabilities` | Derived authority manifest ([authority.md](authority.md)). **Shipped.** |
| `wzi add <pkg>` | Add dependency with capability-diff approval |
| `wzi audit` | Effect/capability/unsafe deltas across dependency updates |
| `wzi explain-memory [path]` | Show uniqueness/reuse/allocation decisions ([memory.md](memory.md)), or `--json` for the same as data. **Shipped**, reporting what the engine decides today: which places are ownership-threaded rather than copied, and how many hops of a path each write uniquifies. |

## Testing beyond v0.1

In order of arrival: effect-handler mocking (fake `time`/`random`/`net` — falls out of
Dial-3 enforcement), snapshot testing, property testing, deterministic-schedule
concurrency tests (the scheduler is ours, so schedules can be recorded and replayed),
fuzzing.

## Design rules for all tooling

1. Every command whose output is an *answer* has a `--json` twin (the human text is a
   rendering of it), and diagnostics additionally emit `--format sarif` for
   CI/code-scanning interop. The twin is the *query's* answer rather than a second
   rendering of it — a parallel implementation drifts, and this one did before it was
   deleted. Three commands are outside the rule because their output is not the
   compiler's: `wzi run` prints what the *program* prints, `wzi repl` is a session rather
   than a command, and `wzi merge` writes a file and answers with its exit status.

   **A failure is an answer too.** A command that cannot do the job at all — an unreadable
   file, a directory with no sources — answers in the format it was asked for: an
   `{"error": {"code", "message"}}` object under `--json`, and under `--format sarif` a
   log whose invocation is `executionSuccessful: false` with a tool-execution notification.
   Prose on stderr is what `--json` exists to avoid, and a caller that has to parse English
   to learn why a run failed has no JSON twin at all.

   **So are the diagnostics of a program that does not check.** A command that refuses to
   run because the program is broken still answers under `--json`, with the diagnostics as
   data — not the rendered text, and not the rendered text *followed by* the JSON, which
   parses as neither.

   **Which stream: the product goes to stdout.** For `wzi check` the product *is* the
   diagnostics, so they go there. Every other command produces something else — a page, an
   effect tree, a memory report — and writes its diagnostics to stderr, so that
   `wzi doc > page.html` yields a page rather than a page with errors in it.

   **Positions count from zero in JSON and from one everywhere else.** `--json` reports
   `line` and `column` the way the LSP does, because its first consumer is an editor and
   converting twice is how a caret ends up one character off. Human text and SARIF both
   count from one, because that is what each of those readers expects. `span` is always a
   byte offset into the file, and is the number to use when the other two disagree.

   **`--format` has no default.** `--json` names the data twin and `--format` names an
   emitter, so a caller may write either; when both are written, `--format` is what was
   asked for. It had a default of `human`, which made a written `--format human`
   indistinguishable from an absent one — so `--json --format human` gave JSON.
2. Anything the compiler knows, a tool can query — no private knowledge. The CLI, the
   JSON-RPC service, the LSP server, and the MCP server are four thin frontends over the
   same query database ([compiler-architecture.md](compiler-architecture.md)). They share
   one dispatch table in the source, so a query added for one is available to all four
   and none can answer a question the others cannot: the MCP tool list is *generated*
   from that table rather than written beside it.
3. Tools never guess: they read WIR-H facts. If a tool wants information the IR lost,
   the fix is to stop erasing it, not to re-derive it heuristically.
4. `wzi fix` applies only `MachineApplicable` suggestions automatically; a **semantic
   merge driver for `uses` clauses** ships with the toolchain so machine-maintained
   effect lines never cause manual merge conflicts (`wzi merge`, **shipped** — install it
   with `git config merge.wzi.driver "wzi merge %O %A %B %A"` and
   `*.wzi merge=wzi` in `.gitattributes`; it resolves a conflict **only** when the two
   sides differ nowhere but their clauses, and resolves it to the **union**, because a
   clause that is too big is a `dead-effect` error with a machine-applicable fix while
   one that is too small would be a silent lie); CI treats effect-*added* as a
   human-ack change (like a lockfile) and effect-*removed* as auto-clean.

   Canonical-name migration is compiler-owned semantic rename, not a collection of text
   fix-its. `wzi fix` computes every cross-file edit and module filename change in memory,
   runs syntax and semantic fixes to a fixed point, formats parseable outputs, and rechecks
   before staging any file. It verifies the backed-up originals still match the analyzed
   revisions, then installs every staged output or restores every original. `--check`
   executes the identical virtual transaction without touching the filesystem.
