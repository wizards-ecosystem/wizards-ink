---
title: Release archives
description: What a Wizzy release archive contains, and how to install, upgrade and remove the toolchain it holds.
sidebar:
  order: 4
---

A release archive is one directory holding the `wzi` toolchain for one platform. You
install it by extracting it and putting its `bin` directory on your `PATH`, and remove it by
deleting the directory. No release has been published yet; until one is, build from source
as [Installation](../installation/#build-from-source) describes. This page describes the
archives the [release workflow](https://github.com/wizards-ecosystem/wizards-ink/blob/main/.github/workflows/release.yml)
builds.

## What an archive contains

`wzi-VERSION-TARGET.tar.gz`, or `.zip` for Windows, unpacks into one directory of the same
name. Every archive holds:

```text
wzi-VERSION-TARGET/
  bin/wzi                  the compiler and every wzi command (wzi.exe on Windows)
  bin/wizrun               the standalone runner for portable bytecode images
  README.md
  LICENSE-MIT  LICENSE-APACHE  NOTICE  TRADEMARK.md
  THIRD-PARTY.md  third-party-notices.txt
```

The two x86-64 Linux archives, `x86_64-unknown-linux-gnu` and `x86_64-unknown-linux-musl`,
also hold what `wzi build` needs to link a standalone native executable:

```text
  bin/wizfiles
  lib/wizzy/bin/                          wizhost and the rust-lld linker
  lib/wizzy/lib/                          the LLVM shared library
  lib/wizzy/x86_64-unknown-linux-musl/    runtime archives, C library and start files
  lib/wizzy/std/                          the standard library sources
  lib/wizzy/skill/                        the agent skill
  lib/wizzy/toolchain.toml                the release, target and language levels
  lib/wizzy/COPYRIGHT.html  lib/wizzy/COPYRIGHT-library.html
```

`wzi build` links native executables on x86-64 Linux only, so the other archives carry the
two binaries, the README and the license files alone. [Downloads](../../downloads/) lists the six
targets.

## Install

1. Download the archive for your platform and `SHA256SUMS`, and verify them as
   [release integrity](../../project/release-integrity/) shows.
2. Extract the archive where the toolchain should live:

   ```sh
   tar -xzf wzi-VERSION-TARGET.tar.gz
   ```

   On Windows, extract the `.zip` with your file manager or `Expand-Archive`.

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

The release workflow is written to check every archive before publishing it: the license,
notice and README files must equal the repository's copies, the binaries must be present
and executable, and the archive is extracted and used to create, format, check, test and
run a new project on the machine that built it. The x86-64 Linux archives also build and
run a native executable. The Arm64 Linux, Windows and Apple silicon archives run the
project steps without a native build. The Intel macOS archive is built on an Apple silicon
machine and is checked but not run. No tag has run the workflow yet.
