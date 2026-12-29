# ADR-0253: macOS process identities use their start time and boot

- Status: accepted
- Date: 2026-12-28
- Amends: [ADR-0202](0202-four-records-follow-the-m2-audit.md) in the hosts that can verify a child identity

## Problem

The macOS process driver could spawn and wait for a child, but every identity it returned was
unavailable. Consequently, a runner could neither confirm a live child nor terminate one it had
started. The host matrix's terminated-child program failed on macOS.

## Program

A service starts a child that waits for work, checks its identity while it is live, then asks its
runner to terminate it. The same runner must leave an identity from an earlier process alone when
the operating system reuses its pid.

## Decision

On macOS, `process.identity` reads the process start time from `proc_pidinfo` and the current
boot-session UUID from `sysctlbyname`. These fill the existing `Identity` fields alongside the pid.
`process.liveness` checks all three fields. A zombie or absent pid is `Gone`; a different start time
or boot is `Mismatched`. If either host query fails, the answer is `Unavailable`, and `terminate`
returns an unsupported-operation error. The runner's existing ownership check still precedes each
host query.

## Rejected

- A pid alone can be reused and cannot confirm which child a runner is about to signal.
- Returning `Live` when either host query fails would grant authority without verification.
- Parsing `ps` output would introduce a subprocess and a locale-dependent identity format.

## Interactions

The check changes no Wizzy syntax, effect row, package identity or executable image. macOS uses the
same child cleanup and signal behavior as the other Unix host driver. A closed child still loses
its runner authority before a liveness or termination request can reach the host.

## Migration status

On macOS, a runner can now confirm and terminate a live child when the host provides both identity
facts. `Unavailable` remains the answer when those facts cannot be read.

## Acceptance

The macOS `host_process` check confirms that a runner sees its own live child. The macOS host
matrix confirms that terminating that child reports its signal status. The existing authorization
and process reuse checks continue to apply.

## Rationale

The operating system supplies a [process start time](https://github.com/apple/darwin-xnu/blob/main/bsd/sys/proc_info.h)
and a boot-session token. Reading them through the existing C library binding gives the same
identity contract that Linux uses without adding a dependency or changing what a runner is
authorized to do.

## Revisit if

The host provides an atomic identity-bound signal operation, or the process start and boot facts
become unavailable on a supported macOS release.
