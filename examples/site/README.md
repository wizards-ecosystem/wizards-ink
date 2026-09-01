# Website examples

These files are the only source for complete Wizzy programs rendered by the website.
`site/scripts/verify-examples.mjs` formats and checks them through `wzi`, runs their test
blocks, executes deterministic programs, and compares stdout with `expected/`.

`diagnostics/typed_hole.wzi` is intentionally incomplete. Its typed-hole warning is
captured from this command and checked for drift:

```sh
wzi check --format json examples/site/diagnostics/typed_hole.wzi
```

The authority denial shown on the homepage is captured and checked from:

```sh
wzi run examples/site/authority.wzi --allow io
```

The concurrency example is VM-only because the reference tree walker does not implement
green threads. The other runnable examples execute under both the default VM and
`--tree-walk`, and the verifier requires identical stdout.
