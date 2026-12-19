---
title: Release integrity
description: How a Wizzy release on GitHub is identified by SHA-256 checksums and a GitHub artifact attestation, and the commands that verify a download.
sidebar:
  order: 3
---

A Wizzy toolchain release on GitHub carries a `SHA256SUMS` file and a GitHub artifact
attestation for each of its files. There is no separate signing key. No release has been
published yet, so no checksum file or attestation exists today; this page describes what
the [release workflow](https://github.com/wizards-ecosystem/wizards-ink/blob/main/.github/workflows/release.yml)
is written to produce, and no tag has run it yet.

## What a release contains

| File                                     | What it is                                                                                               |
| ---------------------------------------- | -------------------------------------------------------------------------------------------------------- |
| `wzi-VERSION-TARGET.tar.gz`              | The toolchain for a Linux or macOS target, described in [release archives](../../learn/release-archive/) |
| `wzi-VERSION-x86_64-pc-windows-msvc.zip` | The toolchain for Windows                                                                                |
| `wizzy-language-skill-VERSION.zip`       | The agent skill                                                                                          |
| `SHA256SUMS`                             | One line per other file: its SHA-256 digest in lowercase hexadecimal, two spaces, its name               |

`VERSION` is the toolchain's version without the tag's `v`, and `TARGET` is one of the
targets on [Downloads](../../downloads/). The release workflow attests every file in the
table, `SHA256SUMS` included, through GitHub's artifact attestations. It does so only for a
tag pushed while the repository is public: a tag in a private repository and a manual
rehearsal produce no attestation.

On a public tag the workflow refuses to attest or publish unless every archive is byte for
byte the archive the release candidate was rehearsed with. Archives are built with a fixed
member order, ownership, permissions and timestamps so a rebuild can be compared. If the
release already exists, the workflow refuses to change it unless its `SHA256SUMS` is
identical.

## Verify a download

Download the archive and `SHA256SUMS` into one directory. With the
[GitHub CLI](https://cli.github.com/), check that the checksum file was attested by this
repository's release workflow, then check the archive against it:

```sh
gh attestation verify SHA256SUMS \
  --repo wizards-ecosystem/wizards-ink \
  --signer-workflow wizards-ecosystem/wizards-ink/.github/workflows/release.yml
sha256sum -c --ignore-missing SHA256SUMS
```

`sha256sum` prints `OK` beside each downloaded file and exits nonzero if any differs.
Because every file is attested, `gh attestation verify` also accepts the archive itself in
place of `SHA256SUMS`.

## What verification establishes

A matching checksum shows the file is the one the checksum file names. The attestation
shows that the file was attested by this repository's release workflow on GitHub Actions.
Neither says the code is free of defects.

No signing key is kept beside the attestation: the attestation already ties each file to
this repository's release workflow, and a second mechanism would add a key to guard without
adding a check. After a release, `cargo install wzi` builds from the crates the same workflow
publishes to crates.io through Trusted Publishing; today the crate name holds an empty
placeholder. `SHA256SUMS` and the attestation cover the GitHub release files, not crates.io. Packages you depend on have their own digests and
signatures, described in the [packages guide](../../guides/packages/#sign-releases-and-pin-the-registry).
