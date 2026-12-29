# ADR-0244: The first preview offers x86-64 Linux only

- Status: accepted
- Date: 2026-12-21
- Amended by: [ADR-0245](0245-public-copy-presents-wizzy-as-finished-with-no-disclaimers.md) (item 2:
  pages name the targets an archive is built for and no longer list the others)
- Applies: [ADR-0127](0127-self-hosting-closes-the-compiler-not-the-runtime.md) (the production compiler is
  written in Wizzy), [ADR-0230](0230-native-code-is-built-ahead-of-time-and-runs-only-what-it-compiled.md)
  item 5 (what an executable is linked from, per target)
- Decided by: the integrator, for the owner to reverse

## Problem

The release workflow built archives for six targets, and each held the compiler written in Rust.
Gate 2 asks for the compiler written in Wizzy, and that compiler exists only as an executable
`wzi build` links. `wzi build` links for x86-64 Linux today. The Windows link needs a toolchain that
has not been built, macOS has no record of how its link stays reproducible, and no runtime archive
exists for Arm64. Four of the six archives therefore could not hold the compiler the preview is about.

## Program

[release.yml](../../.github/workflows/release.yml) is the program: it stages each archive with
`scripts/toolchain.py --frontend wizzy` and runs the first project with the result.

## Decision

1. **The first preview publishes two archives**, `x86_64-unknown-linux-gnu` and
   `x86_64-unknown-linux-musl`. Both hold the compiler written in Wizzy, compiled by itself.
2. **No archive exists for Arm64 Linux, macOS or Windows.** Downloads, the README, STATUS and the
   release pages say so, and no page gives a date or implies one.
3. **A target is added when it can be linked, not before.** It joins once `wzi build` links on it and
   an archive for it passes the same check as the others.

## Reversing it

The owner can reverse this without another decision being touched. The targets are named in the build
matrix of [release.yml](../../.github/workflows/release.yml), `TARGETS` in
[release_artifacts.py](../../scripts/release_artifacts.py), [about.toml](../../about.toml) with the
sentence in [about.hbs](../../about.hbs), and the table on the
[downloads page](../../site/src/content/docs/downloads/index.mdx). Offering the Rust compiler on the
other four targets also means restoring the per-target packaging, the Mach-O check and the
`--cli-only` rehearsal from the parent of the commit that added this record.

## Rejected

- **The Rust compiler on the other targets.** One version would then name two compilers, and a report
  against it would not say which one a person ran.
- **Waiting for every target.** The gate asks for the self-hosted compiler and a complete authority
  path, and both can be shown on one platform.
- **One musl archive for all of Linux.** A static program loads no native library, so the GNU archive
  is the one that runs programs with native bindings.

## Interactions

- **Hosted qualification (G-139)** and **package managers (G-118)** keep their own acceptance. A
  Homebrew, WinGet or Scoop package needs an archive that does not exist yet.
- **crates.io** still receives the Rust compiler, which builds from source on other hosts.
- **Language, effects, memory, concurrency:** none.

## Migration status

None. No release has been made.

## Acceptance

The workflow names two targets, and the archive and manifest checks accept those two and
refuse any other name.

## Rationale

Rust ships official toolchains only for the targets it builds, and leaves the rest of its target
list to source builds. A short true list is easier to trust than a long one with exceptions.

## Revisit if

- `wzi build` links an executable on Windows, macOS or Arm64 Linux.
- The owner wants the Rust compiler offered on more systems before then.
