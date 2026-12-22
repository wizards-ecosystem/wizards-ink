---
title: Release archives
description: What a Wizzy release archive contains, and how to install, upgrade and remove the toolchain it holds.
sidebar:
  order: 4
---

A release archive is one directory holding the `wzi` toolchain for x86-64 Linux. You
install it by extracting it and putting its `bin` directory on your `PATH`, and remove it by
deleting the directory. [GitHub Releases](https://github.com/wizards-ecosystem/wizards-ink/releases)
lists every published version; while it lists none, build from source as [Installation](../installation/#build-from-source) describes. This
page describes the archives the [release workflow](https://github.com/wizards-ecosystem/wizards-ink/blob/main/.github/workflows/release.yml)
builds.

## What an archive contains

There are two archives, one for `x86_64-unknown-linux-gnu` and one for
`x86_64-unknown-linux-musl`. No archive exists for Arm64 Linux, macOS or Windows.
`wzi-VERSION-TARGET.tar.gz` unpacks into one directory of the same name:

```text
wzi-VERSION-TARGET/
  bin/wzi                                 the compiler and every wzi command
  bin/wizrun                              the standalone runner for portable bytecode images
  bin/wizfiles                            the file transactions wzi writes through
  lib/wizzy/bin/                          wizhost, which runs programs, and the rust-lld linker
  lib/wizzy/lib/                          the LLVM shared library
  lib/wizzy/x86_64-unknown-linux-musl/    runtime archives, C library and start files
  lib/wizzy/std/                          the standard library sources
  lib/wizzy/skill/                        the agent skill
  lib/wizzy/toolchain.toml                the release, target and language levels
  lib/wizzy/COPYRIGHT.html  lib/wizzy/COPYRIGHT-library.html
  README.md
  LICENSE-MIT  LICENSE-APACHE  NOTICE  TRADEMARK.md
  THIRD-PARTY.md  third-party-notices.txt
```

`bin/wzi` is the compiler written in Wizzy, compiled by itself, and it is the same static
executable in both archives. The other programs are built for the archive's target. The linker
is the pinned Rust distribution's and needs GNU libc in both, so `wzi build` does not work on a
system that has only musl.

## Install

1. Download the archive for your platform and `SHA256SUMS`, and verify them as
   [release integrity](../../project/release-integrity/) shows.
2. Extract the archive where the toolchain should live:

   ```sh
   tar -xzf wzi-VERSION-TARGET.tar.gz
   ```

3. Add `wzi-VERSION-TARGET/bin` to your `PATH`, then open a new terminal and run
   `wzi --version`.

`wzi` finds `lib/wizzy/` from the real location of its own executable, so keep `bin/` and
`lib/` together in the extracted directory. A symbolic link to `bin/wzi` from another
directory on your `PATH` also works. Continue with [Your first project](../first-project/).

## Upgrade

Extract the new archive beside the old one, change your `PATH` to the new `bin` directory,
run `wzi --version` in a new terminal, then delete the old directory.

A project's `wzi.toml` names the oldest toolchain that builds it under `toolchain`, and a
newer toolchain builds it. A toolchain that does not read the project's language `level`
refuses with `unsupported-level` before compiling anything; nothing downloads or switches
toolchains for you. Upgrading does not make `wzi.lock` stale: the lock records the
toolchain that wrote it only as a note, and an upgraded toolchain builds from the project's
package cache without its registry. [Versioning and compatibility](../../project/versioning/)
says what a new release may change.

## Remove

Delete the `wzi-VERSION-TARGET` directory and remove its `bin` directory from your `PATH`.

The toolchain writes inside your projects, not beside itself: each project keeps a `.wzi/`
directory holding its package cache and build-plugin staging, and `wzi skill install` writes the
skill under the project's `.claude/` or `.agents/` directory. Delete those in a project to
clear them.

## How the archives are checked

The release workflow is written to check both archives before publishing them. The license,
notice and README files, the standard library and the agent skill must equal the repository's
copies, and the programs must be present and executable. Each archive is then extracted on the
machine that built it and used to create, format, check, test and run a new project, and to
build and run a native executable.

The workflow also refuses to publish a compiler that did not reproduce itself. Before a release,
the [bootstrap check](../../design/architecture/#reproducing-the-compiler) builds the compiler
with the Rust one, builds it again with the result, and once more with that, and records the
digests. The last two must be identical, the record must name the released commit, and the
`bin/wzi` in each archive must be the compiler it records.
