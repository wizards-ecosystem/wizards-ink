# Website examples

These files are the only source for complete Wizzy programs rendered by the website.
`site/scripts/verify-examples.mjs` formats and checks them through `wzi`, runs their test
blocks, executes deterministic programs, and compares stdout with `expected/`. The repository
README quotes `audit.wzi` and its output: change them together.

`diagnostics/typed_hole.wzi` is intentionally incomplete. Its typed-hole warning is
captured from this command and checked for drift:

```sh
wzi check --format json examples/site/diagnostics/typed_hole.wzi
```

The authority denial shown on the homepage is captured and checked from:

```sh
wzi run examples/site/authority.wzi --allow io
```
