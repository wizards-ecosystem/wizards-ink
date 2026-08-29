# wizc

The compiler library for [Wizzy](https://github.com/wizards-ecosystem/wizards-ink), a statically
typed language whose compiler knows about effects, resources, authority, and concurrency.

Every Wizzy frontend, the `wzi` CLI, the language server and the MCP server, is a thin
client of the queries in `wizc::api::Session`. Representation-aware code stays behind
`Value` and `Heap`.

Wizzy is pre-0.1 and this crate's API moves with it.

Licensed under either of MIT or Apache-2.0, at your option.
