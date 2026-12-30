---
title: Release integrity
description: How a Wizzy release on GitHub is identified by SHA-256 checksums and a GitHub artifact attestation, and the commands that verify a download.
sidebar:
  order: 3
---

A Wizzy toolchain release on GitHub carries a `SHA256SUMS` file and a GitHub artifact
attestation for each of its files. The workflow checks that GitHub verified the signature
on the source tag. The files themselves use GitHub attestations.
The [release workflow](https://github.com/wizards-ecosystem/wizards-ink/blob/main/.github/workflows/release.yml)
builds and attests them, and published versions appear on
[GitHub Releases](https://github.com/wizards-ecosystem/wizards-ink/releases).

## What a release contains

| File                               | What it is                                                                                              |
| ---------------------------------- | ------------------------------------------------------------------------------------------------------- |
| `wzi-VERSION-TARGET.tar.gz`        | The toolchain for an x86-64 Linux target, described in [release archives](../../learn/release-archive/) |
| `wizzy-language-skill-VERSION.zip` | The agent skill                                                                                         |
| `SHA256SUMS`                       | One line per other file: its SHA-256 digest in lowercase hexadecimal, two spaces, its name              |

`VERSION` is the toolchain's version without the tag's `v`, and `TARGET` is one of the
two targets on [Get Wizzy](../../downloads/). The release workflow attests every file in the
table, `SHA256SUMS` included, through GitHub's artifact attestations. It does so only for a
tag pushed while the repository is public. The workflow fails in a private repository, and a
manual rehearsal publishes and attests nothing.

On a public tag the workflow refuses to attest or publish unless every archive is byte for
byte the archive the release candidate was rehearsed with, and unless the compiler in it is the
one a retained [bootstrap](../../learn/release-archive/#how-the-archives-are-checked) of the
same commit reproduced. Archives are built with a fixed
member order, ownership, permissions and timestamps so a rebuild can be compared. A retry can finish a draft. For a published release it downloads every asset and
compares the complete set with the rebuild. Any difference stops the workflow. A retry
leaves all published files in place.

The signed source tag also names a public rehearsal summary through its
`Wizzy-Agent-Evidence` line. That summary records every required client attempt and the
archive and compiler hashes. Full sessions and independent reviews stay private. Public
validation checks the summary's matrix and release binding; the signer reviews private
execution, session freshness and reviewer independence before signing. A protected release
review precedes the first public attestation, GitHub Release or crate publication.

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

No signing key is kept beside the attestation: the attestation already ties each file to
this repository's release workflow, and a second mechanism would add a key to guard without
adding a check. `SHA256SUMS` and the attestation cover the
GitHub release files. Packages you depend on have their own digests and
signatures, described in the [packages guide](../../guides/packages/#sign-releases-and-pin-the-registry).
