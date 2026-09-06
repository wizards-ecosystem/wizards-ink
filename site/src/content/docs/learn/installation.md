---
title: Installation
description: Build the experimental Wizzy toolchain from its pinned Rust source tree.
sidebar:
  order: 3
---

There are no public Wizzy binaries or released crates today. The repository is private,
no toolchain release exists, and the four crate names are reserved on crates.io only as
`0.0.0` placeholders ([release readiness](../../project/status/#release-readiness)). Do
not use `cargo install wzi`.

For contributors with repository access:

```sh
git clone https://github.com/wizards-ecosystem/wizards-ink
cd wizards-ink
cargo build --locked
cargo run -p wzi -- --help
```

The checked-in `rust-toolchain.toml` selects Rust 1.97.1 for development and release
rehearsals. Cargo metadata declares Rust 1.95 as the consumer floor. Building from the
workspace should use the pinned toolchain and lockfile.

```sh
cargo fmt --all -- --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --locked
```

When the release gate is eventually held, this page must be replaced with commands that
install and verify the exact published artifacts. A draft release or local build is not a
public installation path. See [launch readiness](../../project/launch/readiness/).
