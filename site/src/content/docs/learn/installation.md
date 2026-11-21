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

1. Install Git and [rustup](https://rustup.rs/). On Windows, read step 2 before you run the rustup
   installer, because it asks about the linker. The checked-in `rust-toolchain.toml` selects the
   exact Rust version when you run Cargo inside the checkout. On Windows, choose a
   shallow checkout path; [contributor setup](../../project/contributing/#getting-set-up)
   explains Git's long-path option.
2. Get a system linker:
   - Linux: `cc` from your distribution's `build-essential` or `gcc` package.
   - Windows: the `x86_64-pc-windows-gnu` host, the route every retained Windows run used.
     On a machine with no Visual Studio, `rustup-init` first offers the Visual C++
     prerequisites: choose option 3, "Don't install the prerequisites". At its next menu
     choose "Customize installation" and give `x86_64-pc-windows-gnu` as the default host. If
     rustup is already installed, run `rustup set default-host x86_64-pc-windows-gnu`. That
     host's toolchain ships its own linker, so nothing else is needed. The MSVC host needs the
     build tools the rustup installer offers, and it has not been run.
   - macOS: `xcode-select --install`, which opens an installer that must finish before you
     build. macOS has never been exercised.
3. Clone and build:

   ```sh
   git clone https://github.com/wizards-ecosystem/wizards-ink
   cd wizards-ink
   cargo build --locked
   cargo run -p wzi -- --help
   ```

   The last command prints the command list. The binary is at `target/debug/wzi`
   (`target\debug\wzi.exe` on Windows).

4. Put `wzi` on your `PATH`, which the rest of this documentation assumes. From the
   repository root:

   ```sh
   cargo install --path crates/wzi --locked
   wzi --version
   ```

   The first command builds in release mode and copies `wzi` to `~/.cargo/bin`, which rustup
   adds to `PATH`. The second prints `wzi 0.3.0`. Rerun the install after pulling a new
   revision, because the installed binary does not follow the checkout.

If `cargo build` stops with ``error: linker `cc` not found``, step 2 is missing: install the
linker and run the command again. The untested routes should fail differently. On the MSVC host,
expect an error naming `link.exe`; under Git Bash that name is Git's own `link` command, so
expect ``linking with `link.exe` failed``. On a Mac without the Command Line Tools, expect
``linking with `cc` failed`` with `xcrun: error: invalid active developer path`, or an install
dialog.

The source-build contribution checks are in
[Contributing](../../project/contributing/#getting-set-up). To write and run a program,
continue with [Your first project](../first-project/).

When a release gate is held, this page will be replaced by instructions that install and
verify the published artifacts. A local build is not a public installation path; see
[launch readiness](../../project/launch/readiness/).
