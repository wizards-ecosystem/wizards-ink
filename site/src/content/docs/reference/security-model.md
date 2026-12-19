---
title: Security model
description: What Wizzy reports, checks and enforces about a program's authority, what package approval and artifact integrity cover, and what it does not provide, including any operating-system sandbox.
sidebar:
  order: 6
---

Wizzy reports what a program may do, checks the `uses` clauses you write against it, and
refuses to start a program that needs more than the launch grants. It does not confine a
running process: there is no operating-system sandbox, and a child process or native code
runs with the authority of the user who started it. This page describes the current source
tree. No toolchain has been released.

Authority is what code may access or cause. An effect is one kind of authority: `io` to
print, `fs.read` to read files, `net.listen` to accept connections. The
[effects chapter](../spec/13-effects/) lists them.

## What is and is not provided

| Layer               | Provided today                                                                                            | Where it stops                                                                                                        |
| ------------------- | --------------------------------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------- |
| Effect reporting    | `wzi capabilities` and `wzi effects` report the effects the compiler infers for every function            | A report changes nothing at run time                                                                                  |
| Declared authority  | A function's `uses` clause is checked against what its body reaches                                       | A check on source; a native binding's written `uses` row is trusted, not checked                                      |
| Runtime enforcement | `--allow` and `--deny-all` are checked before `main` runs, and scoped grants bound the capability values  | One grant covers the whole program, dependencies included; ambient operations remain; children and native code escape |
| Package approval    | Installing or updating a dependency shows what its authority, native code, build steps and source changed | A reviewed record in `wzi.lock`, not a limit at run time; directory registries only                                   |
| Artifact integrity  | Packages are pinned by SHA-256 tree digests and can be signed; releases are designed to carry checksums   | Registry metadata has no freshness; no release has been published                                                     |
| OS sandboxing       | Not provided                                                                                              | Specified and not built                                                                                               |

## Effects are reported and declared

The compiler infers the effects of every function from the calls it makes, across the
whole call graph. `wzi effects` prints them per function, and `wzi capabilities` reports
what running the program, calling its public API and running its tests can do. The report
is `tested`, and `wzi capabilities` exits 1 when it may be incomplete.

A `uses` clause declares the effects a function may exercise, and a function with no clause
may exercise none. A private function's clause must match its body in both directions; a
`pub` function's clause is a ceiling its body must stay within. The checks are `tested`:
corpus programs pin the refusals `missing-effect`, `dead-effect` and `ceiling-exceeded`. A
declaration describes code; on its own it confines nothing.

## A launch is checked before main runs

`wzi run`, `wzi test` and `wzi repl` compare the effects the compiled program can reach with
the grants on the command line. With `--allow` or `--deny-all`, a program that needs more is
refused before `main` runs; with neither, the launch grants everything the program
declares. Scoped grants such as `--allow fs.read:<path>` or `--allow net.connect:<host>:<port>`
bound the capability values the program narrows. This is `tested` on Linux. The
[authority reference](../authority/) lists every grant and shows a refused launch.

A permitted launch hands `fn main(caps: Caps)` the root capability, which no expression can
construct. The standard library narrows it into values such as a directory or a network
host, and a function handed one of those holds that and nothing wider. Holding the root is
not an enforcement mechanism by itself: the ambient forms of the operations, such as
`fs.read_text(path)`, remain, so a program that takes no `Caps` is still ambient. A
dependency's `pub` function may not reach ambient authority unless it declares `ambient`
(`ambient-across-boundary`). This is `tested` on one Linux host, held with milestone M2.

The grant is one boundary for the whole program. No dependency runs under a narrower grant
than the program that imports it.

## Package approval records a dependency's authority

`wzi add` and `wzi update` show, for every package they change, six facts: its declared
and inferred effects, its native code, its build steps, where it came from, and its tree
digest. The root `wzi.toml`'s `[policy]` gives each fact `allow`, `warn` or `deny`, and a
denied change is accepted only by an acknowledgment row in `wzi.lock`. `wzi audit`
recomputes the facts of every locked package. This is `tested` on one Linux host against a
directory registry, a local directory; nothing fetches packages over a network. An
unchanged diff does not mean a release is benign. The [packages guide](../../guides/packages/)
walks through an install.

## Artifacts are identified by digest

A package is identified by the SHA-256 digest of its tree, and every command that loads a
project re-hashes the cached tree and refuses one that differs (`artifact-mismatch`). A
registry with a pinned key requires each release to carry an Ed25519 signature from the
publisher its owner list names. A native library is opened only if its bytes hash to the
row `wzi.lock` records. The registry's signed owner and version lists carry no version or
snapshot, so whoever can write the registry directory can serve an older one; that is a
known limitation in [project status](../../project/status/#known-defects-and-limitations).

A toolchain release is designed to carry SHA-256 checksums and a GitHub artifact
attestation, described in [release integrity](../../project/release-integrity/). None has
been published.

## There is no operating-system sandbox

Wizzy's checks bound what Wizzy code can do through the standard library. They do not bound
the process:

- A child process started through `std.process` runs with the host's authority. A
  restricted launch that grants `process` prints `warning[unconfined-child]`.
- A native binding runs with the process's full authority. Under a restricted launch it
  runs only when `--allow native:<module>.<binding>` names it, and the launch prints
  `warning[unconfined-native]`.
- A build plugin's Wizzy code runs under the allowance its package declares, with file
  access bound to a staging directory, but each external tool it starts inherits host
  authority (`warning[unconfined-tool]`).

Sandboxing a program and its child processes at the operating-system level is specified and
not built. Treat a Wizzy program with the trust you would give any native program you run.

## A panic ends its fault domain

A panic is how Wizzy stops on a bug: an out-of-bounds index, integer overflow, division by
zero, a failed `assert`, or `panic(message)`. Ordinary code cannot catch a panic. It unwinds
its task, running cleanup on the way out, and by default ends the process with status 1
([errors chapter](../spec/07-errors/)). A recoverable failure is a `Result` value instead.

`supervise { body }` is the one construct that draws a smaller fault domain. The body runs
as its own task; a panic, a resource limit or a component trap inside it comes back as
`Err(fault)` once the body has cleaned up, and the code holding the `Fault` cannot resume
the failed body. `std.http`'s `serve` runs each request's handler under `supervise` and
answers 500 on that connection when the handler fails, so one request's bug ends that
request and not the service. `supervise` is `tested` on the VM; the 500 answer is
`implemented`. A `supervise` does not contain cancellation, process termination, a deadlock,
a capability denial or a native crash. A guest memory limit reached inside the body comes
back as a fault (`implemented`; no test exceeds the budget inside `supervise`), but memory
the budget does not count, such as a native library's, and a failed host allocation still
end the process.

## Report a vulnerability privately

[Security reporting](../../project/security/) gives the private route and what is in scope.
Anything that assumes Wizzy is an operating-system sandbox is out of scope, because it is
not one.
