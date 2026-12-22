---
title: Installation
description: Install the Wizzy toolchain from a platform archive or build it from source.
sidebar:
  order: 3
---

## Install a release archive

[GitHub Releases](https://github.com/wizards-ecosystem/wizards-ink/releases) lists every published
version, and [Downloads](../../downloads/) names the archives, which are for x86-64 Linux only. While
no version is listed, build from source as below. Extract the whole folder and add its `bin` directory to your `PATH`. Keep `bin`
and `lib` together.
Run `wzi --version` in a new terminal, then follow [Your first project](../first-project/).
[Release archives](../release-archive/) lists what an archive holds and how to upgrade and remove it.

## Build from source

The source repository is not public yet. Until it is, these steps are for contributors who already have access.

Use the Rust toolchain pinned in `rust-toolchain.toml`. The distribution
locations are [GitHub Releases](https://github.com/wizards-ecosystem/wizards-ink/releases)
and [wzi on crates.io](https://crates.io/crates/wzi).

1. Install Git and [rustup](https://rustup.rs/). On Windows, read step 2 before you run the rustup
   installer, because it asks about the linker. Choose a shallow checkout path on Windows.
   [Contributor setup](../../project/contributing/#getting-set-up) explains Git's long-path option.
2. Get a system linker for your platform.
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

   `wzi build` links a standalone executable on x86-64 Linux only.

3. Clone the repository and install the toolchain.

   ```sh
   git clone https://github.com/wizards-ecosystem/wizards-ink
   cd wizards-ink
   cargo install --path crates/wzi --locked
   wzi --version
   ```

   Cargo installs the binary in its install root, usually `~/.cargo/bin`. If your
   shell cannot find `wzi`, open a
   new terminal or add Cargo's binary directory to `PATH`. Rerun the install from
   the checkout after pulling a revision you want to use.

If Cargo reports ``error: linker `cc` not found``, install the linker in step 2 and retry.
The linker named on Windows MSVC is `link.exe`. On macOS, `xcrun: error: invalid active
developer path` points to missing Command Line Tools.

The source-build contribution checks are in
[Contributing](../../project/contributing/#getting-set-up). For highlighting and
diagnostics as you type, set up your editor with [Editor setup](../../guides/editor-setup/).
To write and run a program, continue with [Your first project](../first-project/).
