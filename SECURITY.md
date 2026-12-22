# Reporting a security concern

Report a suspected vulnerability privately through GitHub: open the repository's
**Security** tab and choose **Report a vulnerability**. **Do not put vulnerability details
in a public issue.** There is no security mailbox or other private address. The
same form takes a private [code of conduct](CODE_OF_CONDUCT.md) report.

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

Wizzy is pre-1.0 and has one maintainer, who reads and answers reports as time allows. No
time is promised for a reply or for a fix. The answer comes in the report's own thread and
says whether the report is accepted. An accepted report is fixed on `main` and disclosed
through a GitHub security advisory once the fix exists, crediting the reporter if they wish.
Only `main` and the latest release are fixed.
