---
title: Versioning and compatibility
description: What Wizzy promises about source, toolchain, image, bytecode and package compatibility before 1.0, how a package names its language level and toolchain, and how security fixes ship.
sidebar:
  order: 2
---

Today Wizzy promises no compatibility between development commits. Source that compiles
now may be refused or need changes after a later commit.
The promises below grow in stages, and each stage starts only when its gate is declared
([ADR-0126](../../design/decisions/0126-stability-is-earned-in-stages/)).

## Stability is earned in stages

| Stage                       | Starts when                                                                                          | What it promises                                                                                                                                |
| --------------------------- | ---------------------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------- |
| Greenfield incubation (now) | Already in effect                                                                                    | Nothing between development commits                                                                                                             |
| Foundation baseline         | Gate 1 declares the first language level                                                             | A pinned project stays buildable; later changes come with a supported migration and never silently change what a program means                  |
| Public preview              | Gate 2, the first promoted release                                                                   | Patch releases keep valid source valid; a breaking change comes only with a named language-level transition and a migration or a targeted error |
| 1.0                         | The language has held up under outside backend, package, interop, multicore, library and tooling use | Long-term source compatibility; an incompatible change needs an opt-in language level or a major release                                        |

Neither gate has been declared ([project status](../status/)). Until 1.0, nothing beyond
the current stage's row is promised.

## A language level names how source is read

A language level is a named version of the source language. The first is `2026`, and it is
the only one this toolchain reads; `wzi levels` lists the levels a toolchain reads. A
package names its level in `wzi.toml`, and a package with no `level` is read at `2026`
permanently. Source with no package file is read at the toolchain's current level. A level
holds everything that compiles at it, the graph types `Arena` and `Graph` included. `wzi new`
writes both keys, as in this package file from the compiler's test corpus:

```toml
[package]
name = "pinned"
version = "0.1.0"
level = "2026"
toolchain = "0.0.1"
```

A toolchain reads at most two levels, the current one and the one before it. `wzi fix --to
<level>` moves the root package up one level as one transaction, and packages at different
levels can depend on each other in either direction
([ADR-0217](../../design/decisions/0217-a-package-names-its-language-level-and-a-minimum-toolchain/)).
A form whose meaning changes is refused with a targeted error at one level before it takes
its new meaning, so source never changes meaning silently. No level transition has happened
yet; that machinery has been exercised only on a test-only level.

## The toolchain pin is a minimum

`toolchain` in `[package]` names the oldest release that builds the package. A newer
toolchain builds it; an older one refuses with `toolchain-too-old`, and one that does not
read the package's level refuses with `unsupported-level`, both before anything compiles.
Nothing switches or downloads a toolchain for you.

A toolchain version is `major.minor.patch`, and a release tag is that version with a `v`
in front. A tag with a prerelease part, such as `v0.1.0-rc.1`, is published as a
prerelease. Before 1.0 a release's version names the milestone gate it corresponds to rather
than measuring maturity: a release numbered `0.3.0` will mean the v0.3 gate holds. A build from
source already prints `0.3.0`, the version being worked toward, and that gate is not held
([tooling](../../design/tooling/#distribution)).

## Images and bytecode have their own versions

A language level changes only how source is read. Bytecode, compiled images, the native
ABI, the lockfile and the compiler query protocol keep their own versions and never take a
level.

- **Compiled program images.** `wzi run` and `wzi test` compile a program to an image and
  run it in the same toolchain. The image names its format version, the format changes
  whenever its layout does, and only the toolchain that wrote an image reads it. No `wzi`
  command yet runs an image read from a file. A standalone executable from `wzi build`
  embeds a launch record, not an image.
- **Portable bytecode.** `wzi build --emit image` writes the closed scalar subset described
  in [portable bytecode](../../design/portable-bytecode/), identified as
  `wizzy.bytecode-v1` and run by `wizrun`. That format changes only by a new version.

## Package files have their own versions

The `wzi.toml` schema is closed: an unknown key is refused, never ignored. `wzi.lock`
starts with `lock = "wizzy.lock-v1"`, and a directory registry identifies its protocol as
`wizzy.registry-v1`. Each is at its first version. A toolchain reads only the version it knows
and refuses a lock or a registry of any other; it never guesses at a later format. A lock
records the toolchain that wrote it, and a new
toolchain does not make it stale.

A package's own version follows its public interface. `wzi interface-diff` reports whether
a change to its `pub` items needs a patch, minor or major version, and a widened `uses`
ceiling needs a major one. `wzi publish` makes the same comparison with the release before it in the
registry and refuses a smaller version than the change needs.

## Security fixes

A security fix lands on `main` and is disclosed through a GitHub security advisory once the
fix exists. Only `main` and the latest release are fixed, and no time is promised for a reply
or a fix. A fix to a published release ships as a patch release.
[Security reporting](../security/) gives the private route for a report.
