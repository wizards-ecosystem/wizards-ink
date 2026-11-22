# Tooling, repair and authority

Use the project's pinned `wzi` when it declares one, otherwise `wzi` on `PATH`.

## Repair

- `wzi check --format json` locates every diagnostic; `wzi explain <code>` gives its long
  form. Fix warnings rather than suppress them: the gate is `wzi check --deny-warnings`.
- `wzi fix --check` lists the machine fixes, above all `uses` clauses; `wzi fix` applies
  them to the root package. Read its diff, then rerun the loop.
- A typed hole `???` is a warning. Ask the compiler for its expected type and ranked fits,
  and check a candidate against the surrounding effects and ownership: a type that fits is
  not an authority that fits.

## Queries

`wzi serve` answers one JSON request per line on standard input. `wzi mcp --root <dir>`
exposes the same queries over MCP and refuses any path outside the root. Both advertise
their query names and schemas, among them `diagnostics`, `typeAt`, `expectedType`,
`members`, `definition`, `holes`, `fits`, `contextFor`, `prefixTypability`, `effects`,
`capabilities`, `format` and `explain`; read the advertised schema rather than guessing a
request. A `possible` prefix answer carries a suffix that type-checks, not the intended
change. Without MCP, the CLI answers the same questions: `wzi effects`, `wzi interface`,
`wzi capabilities`.

## Authority

Before running a program:

```sh
wzi check --deny-warnings
wzi capabilities
```

Compare every newly inferred effect with what the user asked for, and ask before adding
filesystem, environment, network, process or other host authority. `--allow` and
`--deny-all` shrink what a launch grants; they are not an operating-system sandbox.
Respect moves, `inout` and cleanup: never replace an ownership diagnostic with shared
state or an undeclared host action.

## Versions

A release archive carries `references/metadata.json` with its toolchain, language levels
and source commit, and `references/language-<level>.md` for a previous level it bundles.
The repository copy tracks the head, whose toolchain `wzi --version` names.
