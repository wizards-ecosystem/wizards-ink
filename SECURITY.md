# Reporting a security concern

Report a suspected vulnerability privately through GitHub: open the repository's
**Security** tab and choose **Report a vulnerability**. **Do not put vulnerability details
in a public issue.** The form is the one private route. The
same form takes a private [code of conduct](CODE_OF_CONDUCT.md) report.

## In scope

A flaw that lets a program or a package cross a boundary Wizzy says it holds, in the
compiler, the runtime, the standard library, the capability and effect checks, or the
package tooling (lockfiles, registry and archive handling, the supply-chain checks).

Out of scope: a crash or wrong answer that crosses no boundary (open an ordinary issue), a
vulnerability in a dependency that Wizzy does not make reachable (report it upstream), and
isolation that belongs to the operating system. Wizzy enforces authority in the compiler and the
runtime, inside the process: the [authority design](docs/design/authority.md) says what compiler
reports and launch grants promise, and [STATUS.md](STATUS.md#operating-notes) says what runs with
host authority.

## What to include

The commit or version, platform, what you observed, which boundary you expected to hold,
and a minimal reproducer. Remove credentials, private source and personal data.

## What to expect

The maintainer handles each report in its own thread. An accepted report is fixed on `main` and
disclosed through a GitHub security advisory once the fix exists, crediting the reporter if they
wish. Fixes land on `main` and in the latest release.
