---
title: Downloads
description: Wizzy release targets, platform archives, and the installation guide.
---

No release has been published yet. This page lists the targets and archive names the first preview release will use. Until then, build Wizzy from source as [Installation](../learn/installation/) describes.

[Release archives](https://github.com/wizards-ecosystem/wizards-ink/releases) ·
[wzi on crates.io](https://crates.io/crates/wzi) ·
[Installation](../learn/installation/) ·
[Verify a download](../project/release-integrity/)

| System  | Architecture      | Release target              | Archive   | Release check           |
| ------- | ----------------- | --------------------------- | --------- | ----------------------- |
| Linux   | x86-64, GNU libc  | `x86_64-unknown-linux-gnu`  | `.tar.gz` | First project and build |
| Linux   | x86-64, musl libc | `x86_64-unknown-linux-musl` | `.tar.gz` | First project and build |
| Linux   | Arm64, GNU libc   | `aarch64-unknown-linux-gnu` | `.tar.gz` | First project, no build |
| macOS   | Intel             | `x86_64-apple-darwin`       | `.tar.gz` | Built, never run        |
| macOS   | Apple silicon     | `aarch64-apple-darwin`      | `.tar.gz` | First project, no build |
| Windows | x86-64            | `x86_64-pc-windows-msvc`    | `.zip`    | First project, no build |

The release workflow builds every archive, extracts it and runs the [first project](../learn/first-project/) with it where the build machine can run it. "Build" means the check also links a standalone executable with `wzi build`, which works on x86-64 Linux only. The workflow does not run the Intel macOS archive. No release tag has run it yet.

Outside the workflow, the toolchain has run on x86-64 Linux, and on Windows through Rust's GNU host. The MSVC host the Windows archive uses has not been run, and macOS has never been exercised.

Archive names follow `wzi-VERSION-TARGET`. The language skill archive is named
`wizzy-language-skill-VERSION.zip`.
