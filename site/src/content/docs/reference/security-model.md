---
title: Security model
description: What Wizzy reports, checks and enforces about a program's authority, what package approval and artifact integrity cover, and how child processes and native code run.
sidebar:
  order: 6
---

Wizzy reports what a program may do, checks the `uses` clauses you write against it, and
refuses to start a program that needs more than the launch grants. These checks govern Wizzy
code; a child process or native code runs with the authority of the user who started it, and
operating-system isolation comes from the container or sandbox you run the program in.

Authority is what code may access or cause. An effect is one kind of authority: `io` to
print, `fs.read` to read files, `net.listen` to accept connections. The
[effects chapter](../spec/13-effects/) lists them.

## The layers

| Layer               | What it does                                                                                              | Where it applies                                                                                        |
| ------------------- | --------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------- |
| Effect reporting    | `wzi capabilities` and `wzi effects` report the effects the compiler infers for every function            | Source, before anything runs                                                                            |
| Declared authority  | A function's `uses` clause is checked against what its body reaches                                       | Source; a native binding's `uses` row is the author's declaration                                       |
| Runtime enforcement | `--allow` and `--deny-all` are checked before `main` runs, and scoped grants bound the capability values  | The whole program, dependencies included; child processes and native code run with the user's authority |
| Package approval    | Installing or updating a dependency shows what its authority, native code, build steps and source changed | The install, as a reviewed record in `wzi.lock`, from a directory registry                              |
| Artifact integrity  | Packages are pinned by SHA-256 tree digests and can be signed; toolchain releases carry checksums         | Every command that loads a project                                                                      |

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
host, and a function handed one of those holds that and nothing wider. The ambient forms of
the operations, such as `fs.read_text(path)`, reach the host directly, so take `Caps` in
`main` and pass capability values to bound what each part of a program can reach. A
dependency's `pub` function may not reach ambient authority unless it declares `ambient`
(`ambient-across-boundary`). This is `tested` on Linux.

The grant is one boundary for the whole program: a dependency runs under the same grant as
the program that imports it.

## Package approval records a dependency's authority

`wzi add` and `wzi update` show, for every package they change, six facts: its declared
and inferred effects, its native code, its build steps, where it came from, and its tree
digest. The root `wzi.toml`'s `[policy]` gives declared effects, inferred effects, native
code, provenance and artifacts `allow`, `warn` or `deny`. The first four default to `warn`;
artifacts defaults to `allow`. A denied change requires an acknowledgment in `wzi.lock`
bound to its package, version, fact and current digest. Build steps require explicit trust
instead of a policy acknowledgment.
`wzi audit` recomputes the facts of every locked package. This is `tested` on Linux against a directory
registry, which is a local directory. The diff shows authority, not intent, so read the source
of a release you depend on. The [packages guide](../../guides/packages/)
walks through an install.

## Artifacts are identified by digest

A package is identified by the SHA-256 digest of its tree, and every command that loads a
project re-hashes the cached tree and refuses one that differs (`artifact-mismatch`). A
registry with a pinned key requires each release to carry an Ed25519 signature from the
publisher its owner list names. A native library is opened only if its bytes hash to the
row `wzi.lock` records. Whoever can write the registry directory chooses which
signed owner and version lists it serves, older ones included, so restrict write access to it.

The release workflow gives each toolchain release SHA-256 checksums and a GitHub artifact
attestation, described in [release integrity](../../project/release-integrity/).

## Child processes and native code run with your authority

Wizzy's checks bound what Wizzy code can do through the standard library. Code outside that
boundary runs with the authority of the process:

- A child process started through `std.process` runs with the host's authority. A
  restricted launch that grants `process` prints `warning[unconfined-child]`.
- A native binding runs with the process's full authority. Under a restricted launch it
  runs only when `--allow native:<module>.<binding>` names it, and the launch prints
  `warning[unconfined-native]`.
- A build plugin's Wizzy code runs under the allowance its package declares, with file
  access bound to a staging directory, but each external tool it starts inherits host
  authority (`warning[unconfined-tool]`).

To confine these at the operating-system level, run the program in a container or under your
system's sandbox, as you would any native program.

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
back as a fault (`tested` on the VM and as native code), but memory
the budget does not count, such as a native library's, and a failed host allocation still
end the process.

## Report a vulnerability privately

[Security reporting](../../project/security/) gives the private route and what is in scope.
Operating-system confinement is out of scope, because it belongs to the system you run on.
