# ADR-0237: A launch is derived from the verified image it runs

- Status: accepted
- Date: 2026-12-12
- Amended on 2026-12-22: the frontend, not the image host, reads the lock for a launch. It checks the
  package file and lock, then states each locked library and component as a digest and a path. The host
  refuses an artifact whose bytes do not match the stated digest, and does not compare that digest with
  `wzi.lock`: the frontend answers for it, as it does for the image. A launch still grants only what the
  verified image reaches
- Supersedes: [ADR-0223](0223-eight-corrections-close-the-security-audit.md) item 8's third limitation
  ("an image carries no native evidence") and item 6 for launches (a verified image holds no code whose
  effects are unknown, so a launch has nothing to refuse for it), [ADR-0230](0230-native-code-is-built-ahead-of-time-and-runs-only-what-it-compiled.md)
  item 8's rule that a launch is computed from the checked source and the image's declarations are matched
  against it
- Amends: [ADR-0214](0214-wir-m-has-one-image-and-the-substrate-reads-it-through-the-verifier.md) (its
  Authority interaction: the image's code, not its entry effects, is what a launch reads),
  ROADMAP row G-109 (the launch from an image)
- Reaffirms: [ADR-0223](0223-eight-corrections-close-the-security-audit.md) item 1 (only the libraries of
  reached and granted bindings load), [ADR-0187](0187-host-modes-are-launch-flags-and-an-audit-is-a-run-report.md)
  (open and restricted launches), [ADR-0208](0208-two-corrections-close-the-claims-audit.md) and
  [ADR-0212](0212-a-restricted-launch-names-every-native-binding-it-runs.md) (a binding runs only when named)

## Problem

A launch is what `wzi run`, `wzi test` and an executable grant before any code runs: the root capability's
effects and their scoped bounds, the native bindings a restricted launch announces, and the binding
declarations whose libraries it opens. Until now stage 0 computed it from the checked source's effect
summary, and ADR-0223 and ADR-0230 required any image read from a file to be matched against a source
check before it ran. The intent, that no file vouches for its own authority, is right. The mechanism ties
every image to the Rust checker: an image the Wizzy compiler wrote can run only after stage 0 re-checks
its source, so the Wizzy compiler can never be the compiler of record, and a compiler that uses a
feature stage 0 lacks (the hop ADR-0225 plans) can never run at all.

## Program

The Wizzy compiler, the package [`compiler/`](../../compiler): its generations are images the bootstrap
harness launches. The restricted launches the corpus pins are
[capability_threats.rs](../../crates/wizc/tests/capability_threats.rs) (callbacks, constants and
defaults that hold authority, scoped grants against ambient paths, bindings granted by name) and
[a_runner_spawns_only_the_executable_its_grant_names.wzi](../../crates/wizc/tests/programs/capabilities/a_runner_spawns_only_the_executable_its_grant_names.wzi).

## Decision

**A launch is derived from the verified program's own code: the host operations and native binding calls
reachable from the entry are its authority, as a WebAssembly module's imports are. No declaration in the
image and no source is read to authorize it, and every launch, stage 0's included, takes this one path.**

1. **Reach.** From the entry body (`fn main()` or one `test` block), every body an operand of a reached
   body names is reached: a call's callee, each arm of a bound requirement call, a function or builtin
   value, a closure's body (and the body its site maps to), a constant's initializer and a default
   argument's body. A struct's `close` is reached exactly when a value of the struct can exist in the
   run: a reached instruction constructs it (a binding's or component's wrapper constructs the resource
   it returns), it is the root `Caps`, or a reached builtin's row can produce it, by the types its result
   names and through the fields of the language's own types; cleanup takes the close from the struct, so
   a value the runtime makes is charged by the builtin that makes it. Every instruction is classified by an exhaustive match, so one added to the table cannot be
   skipped, and a reference outside the program's tables stops the derivation. A builtin instruction's row in
   [language.toml](../../crates/wizir/src/language.toml) gives the effects it carries and whether it reaches
   the host without a capability (an ambient use). A native call names its binding by the constant its
   generated wrapper passes; a forward constant analysis over the body's blocks reads it, and a call
   whose binding is not a constant is charged with every binding its module declares. This is
   `wizir::reach`, which reads a verified `Program` only. An image that declares two bindings at one
   module and item is refused by the reader, so a granted name loads exactly one library.
2. **The launch.** The root holds every reached effect; an open launch opens every reached binding and a
   restricted one only those a `native:` grant names. A restricted launch is refused for a reached effect
   no grant covers, an ambient use only a scoped grant covers, a reached binding no grant names, and a
   `native:` grant that names no reached binding, exactly as before. A `test` block's launch is bounded
   the same way and never refused. Grants are read against the language's effect table. This is
   `Launch::derive`, `Launch::derive_test` and `Launch::unflagged_for` in `wizexec::authority`.
3. **One path.** `wzi run`, `wzi test`, `wzi build`, the REPL and the corpus derive the launch from the
   program they compiled; the bootstrap harness derives it from the image the Wizzy compiler wrote.
   `decode_for`, which matched an image's declarations against a source check, is deleted.
4. **What the image still carries is data the code is checked against, never a grant.** Its `binding`
   and `component` declarations are the contracts the runtime calls through, and a binding the code
   reaches is announced by the class its declaration names. Its entry effects are no longer read by any
   launch.

The derived launch differs from the source-computed one where the source summary held more than the code
can do, and in each case the derived answer is the sound one:

- An effect named only by a row (a function-typed parameter or field, an interface ceiling, a `pub`
  function's reserved headroom, a component import's row) whose reached code never performs it is not
  granted. A row is an upper bound; the code is the fact.
- A function value created and never called is reached: the image cannot tell that it is never called,
  so its effects are granted and a restricted launch must cover them.
- The `ambient` marker of ADR-0194 is a package-boundary declaration no instruction carries; it is no
  longer in a launch. Each ambient use is still seen directly, and a scoped grant still refuses it.
- A binding's `uses` row is a contract the checker holds its callers to; at launch the binding runs only
  when a `native:` grant names it, which already admits code with full host authority, so the row adds
  no grant.
- A grant names an effect the language defines; a program-declared effect, which no instruction can
  perform, is refused as unknown.

## Rejected

- **Match the image against a source check (ADR-0230 item 8).** Sound, but it makes the Rust checker
  part of every launch forever, so no image the Wizzy compiler writes is self-standing and no seed hop
  is possible.
- **Carry the launch, or the entry's effects and native reaches, in the image and verify the claim.**
  A claim the verifier can check against the code is one the host can compute from the code; carrying
  it adds a field that can only disagree. Android's install-time manifest is the cautionary form:
  declared permissions are granted whether or not the code uses them.
- **Trust the producer's signature.** Moves trust from the image to a key and still needs a checker to
  sign; the image is the boundary only if the host reads nothing on faith.
- **Name the binding by an immediate operand of the native call.** The right encoding, as a WebAssembly
  call names its import's index; it changes the instruction format of both compilers and the native
  tier, so the constant analysis stands until a format change carries it.

## Interactions

- Memory: none.
- Effects: the launch reads instruction rows, so a builtin's `uses` in `language.toml` is now load-bearing
  for authority as well as for the checker.
- Authority: the root, its bounds, the announced and opened bindings are derived; ADR-0223 item 1's load
  rule applies to the derived set; the runtime still refuses a call into a binding it did not open.
  The launch is confined by effect, not by scope, for an image from an untrusted producer: the verifier
  checks only the field count of a struct construction, and a capability operation reads its grants and
  bounds from the value's own fields, so code can construct a `Caps` value with any bounds. Every effect
  is still required by the reach, but a scoped grant (`fs.read:/tmp/x`, `net.connect:host`,
  `process:exe`) does not confine a hand-written image. This predates the derivation (source matching
  never compared code either). Until capability values are host-minted values the instruction set cannot
  construct, the host accepts only its own toolchain's output for a scoped launch.
- Concurrency: none; a spawned or supervised body is a closure the reach follows.
- Tooling: `wzi capabilities`, `wzi effects` and `--audit`'s manifest still report the source summary,
  which states promises; the launch states what the code can do.
- Native and component boundaries: a component is loaded when reached at run time, from the lock, as
  before; a binding's contract stays in the image.
- Self-hosting: an image the Wizzy compiler writes runs under the same derived launch as stage 0's, with
  no source check, which is what lets it become the compiler of record and lets a hop run.

## Migration status

Preview. A restricted launch can only accept more programs where the source summary named an effect the
code never performs, and refuse more where a stored function value reaches one; no corpus program
changed outcome.

## Acceptance

A differential over every program the recorded-behaviour corpus runs compared the derived launch with the
source-computed one, open, under `--deny-all`, under exactly the required grants, without each required
effect, with each one scoped, with an unmatched `native:` grant, and for every `test` block: on
2026-12-12, with the reach as it landed (the close rule of item 1 included), all 494 programs gave equal
launches and equal refusals, with no difference.
The restricted-launch tests in [capability_threats.rs](../../crates/wizc/tests/capability_threats.rs),
[native_binding.rs](../../crates/wizc/tests/native_binding.rs) and
[secrets.rs](../../crates/wizc/tests/secrets.rs) pass on the derived launch.

## Rationale

The image is typed and verified (ADR-0228), every host operation is a builtin whose row the language table
fixes, and every reference to code is an operand, so the set of host operations a program can reach is a
property of its code, computable by a host that trusts nothing the producer wrote. That is the WebAssembly
import model on which WASI builds capability-based security, and the object-capability rule that authority
is what a program can reach (Miller, *Robust Composition*, 2006). Following every arm of a bound call is
class-hierarchy reachability (Dean, Grove and Chambers, ECOOP 1995), the standard sound call graph for
dynamic dispatch. Reading the binding operand is constant propagation over the body's control-flow graph
(Kildall, POPL 1973).

## Revisit if

A program the corpus accepts needs a grant only because the reach counts a function value it never calls,
or an image format change gives the native call its binding as an operand, which retires the constant
analysis.
