# Trademark Policy

Wizzy's source code is open under permissive licenses ([LICENSE-MIT](LICENSE-MIT),
[LICENSE-APACHE](LICENSE-APACHE)). The name is not part of that grant.

"Wizzy", "The Wizard's Ink", the `wzi` command name, and the Wizzy logo are trademarks of
Isaac Limb. Neither license conveys them: Apache-2.0 section 6 declines to grant trademark
rights explicitly, and the MIT license grants copyright permissions only.

The whole policy in one sentence: **use the name to describe what something is, not to
name what something is.**

This document is about the name. It places no condition on your use of the code, and
nothing here restricts what either license already permits.

## You do not need permission to

- Say your software is written in Wizzy, compiles Wizzy, targets Wizzy, embeds Wizzy, or
  is compatible with Wizzy.
- Name a library, tool, or package for what it does with Wizzy as a descriptor:
  `wizzy-json`, "a Wizzy web framework", "Wizzy bindings for SQLite".
- Redistribute unmodified Wizzy releases as Wizzy, including through package managers and
  operating-system distributions. Patches that a distribution normally applies to make a
  package build and run are still unmodified for this purpose.
- Write, teach, publish, record, stream, or speak about Wizzy, including commercially, and
  use the logo to show that Wizzy is the subject.
- Run a user group, meetup, or conference about Wizzy and say so in its name, so long as
  it does not read as an official project event.
- Use the unmodified logo to link to the project.

## You do need permission to

- Call a modified compiler, runtime, or toolchain "Wizzy", or anything near enough to be
  mistaken for it. **A fork that changes behavior ships under its own name.** It may, and
  should, say it is derived from Wizzy.
- Use the marks so as to state or imply that the project endorses, sponsors, certifies, or
  maintains your product, service, event, or credential.
- Use the marks in your company name, product name, domain name, or as your own logo.
- Register the marks, or anything confusingly similar, as a trademark anywhere.
- Sell merchandise carrying the marks.
- Modify the logo or place it inside another logo.

## Why a fork renames

A programming language is a compatibility promise. When two different compilers answer to
the same name, a program that runs under one and fails under the other has no way to say
which one was wrong, and every bug report, benchmark, and security advisory inherits that
ambiguity. Renaming is not a restriction on the fork's freedom; it is what keeps the
promise attached to something checkable.

This is also the project's only real attribution mechanism. Permissive licenses require
that a copy carry the license text, and no more than that. They do not require anyone to
say the name. Reserving the name is what makes "derived from Wizzy" the accurate thing for
a fork to say.

## Crediting Wizzy

Nothing below is required. It is what the project asks for, and what it will ask for in
its own materials.

If Wizzy was useful to you, say so in the form that fits: "Built with Wizzy", "Powered by
Wizzy", a line in your README, or a link to the project. If you ship a modified
distribution, name Wizzy as the upstream in your README and your release notes.

What the licenses do require, if you redistribute Wizzy or a derivative:

- Keep the copyright notice and license text, per [LICENSE-MIT](LICENSE-MIT) or
  [LICENSE-APACHE](LICENSE-APACHE), whichever you take.
- Under Apache-2.0, reproduce the attribution text in [NOTICE](NOTICE) wherever your
  distribution normally displays third-party notices (Apache-2.0 section 4(d)).

Compiling a program with `wzi` is not redistributing Wizzy. Programs you write and build
are yours, and you owe the project nothing for them.

## Asking

Open an issue describing the use. For anything you would rather not raise in public, use
the private owner channel in [GOVERNANCE.md](GOVERNANCE.md#releases-and-publication).
Permission for a specific, described use is usually quick and usually yes. The cases this
policy reserves are the ones where a user could be misled about what they are running or
who stands behind it.

## Changes

The owner amends this policy through the process in [GOVERNANCE.md](GOVERNANCE.md).
Permission already granted in writing for a specific use is not withdrawn by a later
amendment.
