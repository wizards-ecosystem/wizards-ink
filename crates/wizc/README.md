# wizc

`wizc` is the compiler library for
[Wizzy](https://github.com/wizards-ecosystem/wizards-ink), with queries for syntax,
types, effects, diagnostics, and edits.

Every Wizzy frontend, the `wzi` CLI, the language server and the MCP server, is a thin
client of the queries in `wizc::api::Session`. Representation-aware code stays behind
`Value` and `Heap`.

The API is experimental and moves with the language. See the
[compiler architecture](https://github.com/wizards-ecosystem/wizards-ink/blob/main/docs/design/compiler-architecture.md)
for its boundaries and
[STATUS.md](https://github.com/wizards-ecosystem/wizards-ink/blob/main/STATUS.md) for
implementation and release limits.

Licensed under [MIT](LICENSE-MIT) OR [Apache-2.0](LICENSE-APACHE), at your option.
[NOTICE](NOTICE) carries distribution attribution; the
[trademark policy](https://github.com/wizards-ecosystem/wizards-ink/blob/main/TRADEMARK.md)
governs the names and logo.
