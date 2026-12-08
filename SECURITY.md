# Reporting a security concern

Report a suspected vulnerability privately through GitHub: open the repository's
**Security** tab and choose **Report a vulnerability**. **Do not put vulnerability details
in a public issue or discussion.**

## In scope

A flaw that lets a program or a package cross a boundary Wizzy says it holds, in the
compiler, the runtime, the standard library, the capability and effect checks, or the
package tooling (lockfiles, registry and archive handling, the supply-chain checks).

Out of scope: a crash or wrong answer that crosses no boundary (open an ordinary issue), a
vulnerability in a dependency that Wizzy does not make reachable (report it upstream), and
anything that assumes Wizzy is an operating-system sandbox. It is not one: the
[authority design](docs/design/authority.md) says what compiler reports and launch grants
promise, and [STATUS.md](STATUS.md) lists the known limits.

## What to include

The commit or version, platform, what you observed, which boundary you expected to hold,
and a minimal reproducer. Remove credentials, private source and personal data.

## What to expect

Reports are read by the maintainer, who answers in the report's own thread, says whether
it is accepted, and fixes it on `main`. An accepted report is disclosed through a GitHub
security advisory once a fix exists, crediting the reporter if they wish. The project is
pre-1.0 and run by one maintainer, so it makes no promise about timing; only `main` and
the latest release are fixed.
