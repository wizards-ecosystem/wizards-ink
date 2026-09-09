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
   exact Rust version when you run Cargo inside the checkout. On Windows, choose a
   shallow checkout path; [contributor setup](../../project/contributing/#getting-set-up)
   explains Git's long-path option.
2. Clone and build:

   ```sh
   git clone https://github.com/wizards-ecosystem/wizards-ink
   cd wizards-ink
   cargo build --locked
   cargo run -p wzi -- --help
   ```

   The last command prints the command list. The binary is at `target/debug/wzi`
   (`target\debug\wzi.exe` on Windows).

The source-build contribution checks are in
[Contributing](../../project/contributing/#getting-set-up). To write and run a program,
continue with [Your first project](../first-project/).

When a release gate is held, this page will be replaced by instructions that install and
verify the published artifacts. A local build is not a public installation path; see
[launch readiness](../../project/launch/readiness/).
