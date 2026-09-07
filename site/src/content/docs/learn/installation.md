---
title: Installation
description: Build the wzi toolchain from the repository with the pinned Rust toolchain. There are no released binaries yet.
sidebar:
  order: 3
---

Wizzy has no published binaries or released crates. The repository is private, and the
four crate names on crates.io are `0.0.0` placeholders that install nothing
([release readiness](../../project/status/#release-readiness)). Do not run
`cargo install wzi`.

If you have repository access, build the compiler from source:

1. Install [rustup](https://rustup.rs/). The checked-in `rust-toolchain.toml` selects the
   exact Rust version (1.97.1 today) when you run Cargo inside the checkout.
2. Clone and build:

   ```sh
   git clone https://github.com/wizards-ecosystem/wizards-ink
   cd wizards-ink
   cargo build --locked
   cargo run -p wzi -- --help
   ```

   The last command prints the command list. The binary is at `target/debug/wzi`
   (`target\debug\wzi.exe` on Windows).

3. Optionally confirm the tree is healthy with the same checks CI runs:

   ```sh
   cargo fmt --all -- --check
   cargo clippy --all-targets --locked -- -D warnings
   cargo test --locked
   ```

On Windows, clone into a shallow directory or run
`git config --global core.longpaths true` first: some test fixture paths are long, and a
checkout that exceeds the default path limit is silently incomplete.

When a release gate is held, this page will be replaced by instructions that install and
verify the published artifacts. A local build is not a public installation path; see
[launch readiness](../../project/launch/readiness/).
