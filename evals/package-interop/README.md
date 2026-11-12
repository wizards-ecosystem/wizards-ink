# Package interop

The witness workspace for packages that receive less authority than their caller holds.

- `registry/` is a `wizzy.registry-v1` directory; `wzi publish --registry registry` wrote it.
- `narrowed/` is the consumer: it hands the `reporter` package a read-only directory and one host and port, both revocable; it also stores a callback over them and calls it again after revoking.
- `expected/` holds the stdout and the per-operation enforcers of `narrowed`, in open and restricted mode.

`crates/wzi/tests/cli.rs` runs `narrowed` in both modes against a real listener.
