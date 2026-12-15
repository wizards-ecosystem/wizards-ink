# Portable bytecode and runtime

`wzi build` compiles a program in a closed scalar subset of Wizzy to a versioned image,
and `wizrun`, a detached runtime that does not link the compiler, executes it.

This page is the exact contract: the file layout, the instructions, the validation an
image must pass before any platform operation runs, the source boundary, and the
runtime's limits.

Decision: [ADR-0114](../decisions/0114-portable-bytecode-is-a-closed-runtime-contract.md).

This image is not the compiler's output format. A compiled program of the whole language has
its own serialized form, the [WIR-M image](compiler-architecture.md#the-wir-m-image), which the
toolchain's own verifier and VM read and nothing outside the toolchain pins
([ADR-0214](../decisions/0214-wir-m-has-one-image-and-the-substrate-reads-it-through-the-verifier.md)).

From the repository root, `wzi build` is the compiler boundary and `wizrun` is the
detached host adapter:

```text
wzi build src/main.wzi --emit image --output program.wzb
wizrun program.wzb
```

The first command creates `program.wzb`; the second exits with status zero and prints the
program's console output.

The output path must not exist. Publication uses a same-directory staged inode and an
atomic no-clobber link, so a build never follows or truncates an existing link. A refused
check, unsupported instruction, invalid image, staged write, staged sync, or failed link
never installs the destination. The staging guard removes its private name on every such
return; if the filesystem also refuses that cleanup, the returned error names both
failures. The link is the commit point. Errors synchronizing the committed metadata or
removing the staging name are reported as warnings because the destination already exists
and cannot be truthfully reported as an unpublished failure. The containing directory is
synchronized after publication on platforms where `std` supports directory handles.

## ABI identities

| Contract | Version 1 token |
| --- | --- |
| Artifact | `wizzy.bytecode-v1` |
| Runtime | `wizzy.runtime-v1` |
| Platform-import encoding | `wizzy.effects-v1` |

These tokens identify the language-owned contracts. A platform handoff separately names
its target and platform ABI and does not turn effect requirements into authority.

## File layout

Every integer is little-endian. Every count and index is an unsigned 32-bit integer.
Strings are canonical UTF-8 bytes and are not terminated.

| Offset/sequence | Field |
| --- | --- |
| 0 | eight bytes `57 49 5a 41 52 54 00 00` (`WIZART\0\0`) |
| 8 | format major, `u16`, exactly 1 |
| 10 | format minor, `u16`, exactly 0 |
| 12 | exact total file length, `u32` |
| 16 | entry body index |
| 20 | string count |
| 24 | body count |
| 28 | exact platform-import bit set, stored as `u32` |
| next | each string: byte length followed by that many bytes |
| next | each body: parameter count, register count, result type, parameter types,
  instruction count, instructions |

The file is at most 64 MiB. String count, body count, bytes in one string, instructions in
one body, total instructions, parameters in one body, and registers in one body are each at
most 1,048,576. Value-type bytes are 0 for `Int`, 1 for `Bool`, 2 for `String`, and 3 for
unit. The entry body is body zero, takes no parameters, and returns unit. Calls name an
existing body, use an in-bounds contiguous argument window, and have exactly the callee's
arity.

Strings are strictly ordered by UTF-8 bytes, contain no duplicate or unused entry, and
bodies occur in breadth-first discovery order from the entry, following call sites in
instruction order. Every body must be discovered. These rules make semantically redundant
pool and body layouts invalid rather than alternate encodings of the same image.

Every register, string, body, and jump reference is checked before execution. A bounded
dataflow verifier then proves initialization and value types across branches, moves, calls,
and returns. The sum of register-by-instruction state cells across the whole image is capped
at 64 MiB, not separately per body. Work-list processing has an additional deterministic
budget of three register-state transfers per permitted cell, covering one state read and at
most two successor merges. A nonterminal final instruction, unknown value, malformed
boolean, unsupported version, length mismatch, or trailing byte is refused before a
platform operation can run.

Import bit 0 names newline-terminated standard output and bit 1 names exact diagnostic
output. All other bits are invalid. The declared set must exactly equal all platform
builtin-call opcodes retained in the image; like the language effect projection, this may
conservatively include a dead branch. Panic is an internal terminal, not a platform import.
This metadata lets a launcher inspect requirements; it never grants them.

## Instructions

Payload columns are written in encoding order after the one-byte opcode.

| Opcode | Instruction | Payload |
| ---: | --- | --- |
| 0 | no operation | none |
| 1 | integer literal | destination, `i64` value |
| 2 | boolean literal | destination, one byte 0 or 1 |
| 3 | string literal | destination, string index |
| 4 | unit literal | destination |
| 5 | copy register | destination, source |
| 6 | move register | destination, source |
| 7 | release register | register |
| 8 to 12 | add, subtract, multiply, divide, remainder | destination, left, right |
| 13 to 17 | immediate add, subtract, multiply, divide, remainder | destination, source, `i64` value |
| 18 | negate integer | destination, source |
| 19 | boolean not | destination, source |
| 20 to 25 | equal, not equal, less, less/equal, greater, greater/equal | destination, left, right |
| 26 | jump | target instruction |
| 27 to 28 | jump if false/true | condition, target instruction |
| 29 | direct body call | destination, body, first argument, argument count |
| 30 | platform/builtin call | destination, builtin byte, first argument, argument count |
| 31 | return | source |

Builtin bytes are 0 for newline-terminated console output, 1 for exact diagnostic-console
output, and 2 for panic. All take one string. The runtime returns unit from the two output
operations and terminates with owned panic data for the third. Integer arithmetic is
checked in every build; zero division and overflow are traps. Strings compare by contents,
not pool index.

## Version 1 source boundary

The compiler emits only bodies reachable from `main` and only strings those bodies use.
Version 1 accepts the monomorphic scalar core: integers, booleans, strings, unit, scalar
locals, checked integer arithmetic, comparisons, branches, direct functions with explicit
arguments, console output, and panic. It rejects floating point, generic signatures,
default arguments, constants, closures/captures, resources, aggregates, projection,
formatting, iteration, indirect calls, `inout`, and structured concurrency with a typed
error. A called function that computes in a fixed-width integer, raw float, or `Bytes`
domain is refused by name before its instructions are translated: "body `header` computes
in Bytes, which portable bytecode v1 does not carry". Unsupported instructions confined to
uncalled bodies do not contaminate an otherwise portable artifact.

A capability-taking entry, `fn main(caps: Caps)`
([spec/09](../spec/09-modules.md)), is refused here with its own build error rather than
squeezed through the scalar contract. The root capability is a host-provided value, and
version 1 has no way to encode one: erasing the parameter would run the entry without the
root it was checked to receive, and passing a string standing for the grant would make an
authority claim the runtime cannot enforce. `wzi run` executes such a program, a
zero-parameter `main` stays portable, and the portable capability ABI belongs to a later
versioned image. `wizrt` is unchanged by this: its verifier already requires an entry with
no parameters, and that rule is part of what makes an artifact's entry shape unforgeable.

Both frontends check the typed expressions of reachable functions, including
parameter defaults, before types can disappear during translation. Stage 0
passes its checked program directly to the encoder. The Wizzy frontend sends
WIR-M to the private host, which verifies the image and uses the same encoder.
The encoder checks the entry, signatures and operations it translates.
Adding an operation requires its portable representation, decoder validation,
runtime implementation, compiler/runtime differential fixture, and a refusal test for the
old boundary.

## Runtime boundary

`wizrt` is `no_std + alloc`; it depends only on `core` and `alloc`. It owns decoding,
validation, the value/register machine, checked arithmetic, execution budgets, and the
`TargetDriver` trait, which names the target's whole request set (console, handles, ring
I/O with cancel, monotonic time, spawn and the bootstrap channel) and no environment or
filesystem-root request ([ADR-0199](../decisions/0199-two-drivers-two-budgets-one-deferred-output.md)). Default execution permits 10,000,000 instructions, 65,536 call frames,
1,048,576 live registers, and 64 MiB of cumulative driver output. Output is charged
before allocation or callback, so exceeding the limit cannot partially perform the next
write. `run_with_limits` and `execute_with_limits` let a host choose stricter or larger
explicit budgets. All runtime-owned growth uses fallible allocation. It contains no parser,
checker, AST, compiler maps, paths, filesystem, clock, environment, process, or host stream
implementation. A driver callback controls its own latency and must apply any additional
target-specific deadline or backpressure policy.

[ADR-0137](../decisions/0137-call-depth-is-a-declared-execution-budget.md) extends only
the host depth outcome here: report `resource-limit` for `guest-call-depth`, configured
maximum and attempted count, with logical body/PC attribution when source is absent.
The `wizrt` adapter implements that typed outcome; the
[G-027 record](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/guest-depth-runtime-2026-09-05.md) is its evidence and
[STATUS.md](../../STATUS.md) states what holds today. Version 1's image bytes,
validation, supported scalar surface and other
quotas do not change. The shared portable configuration range is 0 through 65,536,
including root admission. Default-argument and aggregate bodies remain unsupported. `wizrt`
stays independent of the compiler; sharing the small admission law introduces no compiler
dependency and no second artifact interpreter.

`wizrun` is the `std` host adapter and depends on `wizrt`, not `wizc`. A target adapter
implements the same two current console operations. The runtime never grants an operation
because an artifact names an effect; the adapter supplies only authority the launcher has
already chosen.

The unpublished `wizrt-target-witness` crate is the minimal target-side seam check. It
implements both console operations with `core` and fallible `alloc` strings. Its production
dependency closure contains only `wizrt` and no compiler or host I/O; its host-side
differential test uses `wizc` as a development dependency. From the repository root, build
the production closure for the bare target with:

```text
cargo check -p wizrt -p wizrt-target-witness --target x86_64-unknown-none --locked
```

Success exits with status zero after checking both crates for that target.

The compiler artifact differential runs one source-built fixture through both the ordinary
host capture and this allocation-only adapter and requires identical output. The witness is
not a Wizard's OS adapter or an ABI claim; the OS supplies its real callbacks after it pins
this language-owned artifact and runtime contract.
