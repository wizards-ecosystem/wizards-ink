---
title: Installation
description: Build and install the Wizzy toolchain from source, or install it from a release archive.
sidebar:
  order: 3
---

Install Wizzy from its repository. On x86-64 Linux the toolchain includes the linker and runtime
archives that `wzi build` uses to make standalone executables.

## Build from source

The checkout pins its Rust toolchain in `rust-toolchain.toml`, and rustup installs it on the first
build. Install from the checkout in step 4; the `wzi` name on crates.io only reserves the name.
The reference platform is x86-64 Linux.

1. Install Git and [rustup](https://rustup.rs/). On Windows, read step 2 before you run the rustup
   installer, because it asks about the linker. Choose a shallow checkout path on Windows.
   [Contributor setup](../../project/contributing/#getting-set-up) explains Git's long-path option.
2. Get a system linker for your platform.
   - Linux: `cc` from your distribution's `build-essential` or `gcc` package. For the native
     toolchain use x86-64 Linux with GNU libc, Python 3.11 or newer and `musl-gcc` from
     `musl-tools`. The bundled linker runs on GNU libc and links static musl executables.
   - Windows: use `x86_64-pc-windows-msvc` with the Visual Studio C++ build tools or
     `x86_64-pc-windows-gnu` with its bundled linker.
     On a machine with no Visual Studio, `rustup-init` first offers the Visual C++
     prerequisites: choose option 3, "Don't install the prerequisites". At its next menu
     choose "Customize installation" and give `x86_64-pc-windows-gnu` as the default host. If
     rustup is already installed, run `rustup set default-host x86_64-pc-windows-gnu`. That
     host's toolchain ships its own linker, so nothing else is needed.
   - macOS: `xcode-select --install`, which opens an installer that must finish before you
     build.

3. Clone the repository.

   ```sh
   git clone https://github.com/wizards-ecosystem/wizards-ink
   cd wizards-ink
   ```

4. On x86-64 Linux, choose a new installation directory and put its `bin` first on `PATH`.

   ```sh
   python3 scripts/toolchain.py "$HOME/.local/wizzy"
   export PATH="$HOME/.local/wizzy/bin:$PATH"
   wzi --version
   wzi new hello_wizzy
   cd hello_wizzy
   wzi build --output hello
   ./hello
   ```

   The executable prints `Hello, Wizzy!`. Keep `bin` and `lib` together and add the
   `export` line to your shell profile. To upgrade, stage into a new directory and switch
   `PATH`. If `wzi build` reports a missing linker or runtime, check `command -v wzi`
   and select the staged compiler.

   On other systems, install the compiler, VM, test runner, formatter, package tools
   and language server with `cargo install --path crates/wzi --locked`. Add Cargo's
   binary directory (usually `~/.cargo/bin`) to `PATH`, then run `wzi --version`.

If Cargo reports ``error: linker `cc` not found``, install the linker in step 2 and retry.
If the error names `link.exe`, rustup is using the MSVC host: switch to the GNU host in step 2.
On macOS, `xcrun: error: invalid active
developer path` points to missing Command Line Tools.

## Install a release archive

The release workflow packages `wzi` for x86-64 Linux, and published versions appear on
[GitHub Releases](https://github.com/wizards-ecosystem/wizards-ink/releases). Extract the whole
folder, keep `bin` and `lib` together, and add its `bin` directory to your `PATH`. Run
`wzi --version` in a new terminal. [Release archives](../release-archive/) lists what an archive
holds and how to upgrade and remove it.

## Next steps

The source-build contribution checks are in
[Contributing](../../project/contributing/#getting-set-up). For highlighting and
diagnostics as you type, set up your editor with [Editor setup](../../guides/editor-setup/).
To write and run a program, continue with [Your first project](../first-project/).
