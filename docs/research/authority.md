# Research: Authority — Stress-Testing the Layered Capability Model

Date: 2026-08-23 · Status: findings adopted via
[ADR-0018](../decisions/0018-research-pass-refinements.md) · Normative text:
[design/authority.md](../design/authority.md)

## A. Findings

### 1. Object-capability theory — what the language must enforce

Miller's *Robust Composition* thesis: capabilities are ordinary unforgeable references;
authority flows only by parenthood, endowment, introduction, and initial conditions. An
ocap language must guarantee memory safety, **no global mutable state** (Joe-E bans
mutable statics as ambient channels), **no ambient stdlib authority** (Joe-E's "taming"
blocks `new File(name)` — a string is forgeable, a File capability is not), and
encapsulation. Wizzy's value semantics + no globals + `main(caps)` satisfies these
structurally — *except* the Dial-3 convenience free functions, which turn a forgeable
string into authority: definitionally ambient. A subtle point Wizzy gets right: ocap
references are copyable — what matters is that nothing *mints* one from nothing; each
capability type's constructor must be private to the runtime.

### 2. Deployed systems — granularity and prompt-model lessons

**WASI 0.2 / component model** is the strongest precedent *for* Wizzy: a component's WIT
"world" declares every import — a machine-derived capability manifest, never
hand-written. **Capsicum**: capability mode works by cutting off global namespaces; its
retrofit pain says entry-point provisioning must be the *native* idiom. **CHERI**'s
hybrid mode shows strict/convenient code can coexist **iff the boundary is explicit and
visible**. **Deno** (NDSS 2025 study) is the failure catalog: `--allow-run`/`--allow-ffi`
are total escapes; developers defaulted to `--allow-all` because nothing tells you what a
program needs — the missing tool is exactly Wizzy's effect system. **Android** (SOUPS
2012/2017): users grant ~84% of permission requests and read nothing — **diffs beat
lists; lists get rubber-stamped**. **Java SecurityManager** (JEP 411) failed on three
axes Wizzy avoids: hand-written policy separate from code; stack-walking enforcement
requiring every library's cooperation; wrong trust unit (process, not package).

### 3. Effects↔capabilities correspondence

**Scala Caprese** (capture checking) is the nearest theoretical neighbor and validates
the architecture: capabilities are values; a function's capture set is its effect;
capture sets can be inferred bottom-up (so machine-maintained clauses are theoretically
sound); the hard cases are function values and generics (capture-polymorphic types,
"reach capabilities" for over-approximation through data). **Effekt** shows the
second-class alternative (precise but restrictive). Wizzy's position — first-class
capability values + nominal effects — means **effects are an over-approximation of
possible authority, not a proof of exercised authority**: sound in one direction (no
false negatives), false positives guaranteed. **Google's capslock** (capability analysis
for Go, surfaced on deps.dev) is `wzi capabilities` built as an afterthought; its caveats
are our requirements: dynamic dispatch inflates capability sets; FFI/unsafe collapses to
`ARBITRARY_EXECUTION`; the killer app is capability **diffs on dependency upgrades**.

### 4. Parameterized/indexed effects

Value-indexed effects (`net("api.example.com")` as a static effect) exist only in
research (indexed/graded monads, F*, Granule); no production language ships them —
hosts are runtime values and the lattice goes undecidable. Every deployed system with
host-granularity (Deno flags, Cloudflare, WASI worlds) does it at the **capability-value
layer**. The honest architecture: **static effects give the CATEGORY; capability values
give the SCOPE; manifests show categories plus best-effort scopes** (recovered by
constant-propagating literal arguments to attenuation calls — covering the dominant case
of a package talking to *its* API).

### 5. Supply-chain tooling

cargo-vet/crev: human audit scales only with shared audit pools, and audits want a
concrete question to answer — which an effect system provides. Socket.dev heuristically
reconstructs what Wizzy would know exactly. capslock's upgrade-diff workflow is the
proven pattern.

### 6. Linear capabilities

Austral/Move: capability-as-linear-type works when authority is fused with **protocol
state**. Copyable capability = pure permission (reading twice is fine). Linear = using it
twice, or dropping it silently, is a bug (transactions, one-shot tokens, locks,
revocation handles).

## B. Cracks found

1. **Two-stdlibs / ambient-Dial-3 problem (structural).** Free functions threading a
   hidden default capability = a hidden global; cap-strictness becomes a whole-program
   property. Fix: **one stdlib, capability-shaped**, free functions as sugar over an
   implicit parameter carried by a distinguished **`ambient` effect** — cap-strict mode
   = deny `ambient`; a dependency's ambient use shows red-flagged in its manifest;
   migration is mechanical. (CHERI's precedent: hybrid is fine iff the boundary is
   visible in the type/effect system.)
2. **Flags vs. capabilities double bookkeeping.** Fix: `--allow`/`--deny` are
   *normatively defined* as pre-`main` attenuation of the root capability — one
   attenuation semantics, one scope syntax, one error message ("the capability you hold
   does not include X").
3. **Derivation unsoundness at escape hatches.** FFI/unsafe/spawn/dynamic-load void the
   analysis. Fix: top-of-lattice effects (`unsafe.ffi`, `proc.spawn`) rendered in
   manifests as **full-authority equivalent**, never peers of `fs.read`; silencing the
   diff requires an explicit audit entry.
4. **Higher-order over-approximation** ("every middleware package requests
   everything"). Fix: effect polymorphism default for function parameters; manifests
   report only a package's **ground effects** (effects not discharged into a caller's
   effect variable).
5. **Capability laundering via stored closures.** A package can stash broad caps at init;
   category stays right, scope story misleads. Fix (v0.1-honest): manifests claim
   categories as sound, scopes as "observed attenuations (best-effort)"; reserve syntax
   space for Caprese-style capture annotations before ever promising sound scopes.
6. **Prompt fatigue.** Fix: approve-by-diff only; first install shows the full manifest
   once; upgrades show deltas; CI fails on unacknowledged deltas; acknowledgments live in
   the lockfile.

## C. Recommendations (adopted)

1. Convenience functions = sugar over an implicit capability parameter carried by the
   `ambient` effect; cap-strict = deny `ambient` at a package/program boundary.
2. Manifest derivation rule: union of **ground effects** of public API + init code;
   entries as `category [+ scope*]` with scopes from literal-argument constant
   propagation; anything reaching `unsafe.ffi`/`proc.spawn`/dynamic-load reported as
   ⊤ (full authority). Categories sound; scopes best-effort. Surfaced as diffs;
   acknowledgments in the lockfile.
3. Flags = pre-`main` attenuation, normatively.
4. Capabilities are **copyable values by default**; `resource`-typed only when authority
   is fused with protocol state or aliasing is the hazard (DbTransaction, one-shot
   tokens, locks, revocation handles). Attenuators on resource caps borrow, not consume.
5. No capture checking promised in v0.1; syntax space reserved for the upgrade path.

## D. Sources

[Miller, Robust Composition](http://erights.org/talks/thesis/markm-thesis.pdf) ·
[Joe-E](https://en.wikipedia.org/wiki/Joe-E) · [Emily](https://skyhunter.com/marcs/emily.pdf) ·
[WASI 0.2](https://bytecodealliance.org/articles/WASI-0.2) ·
[Capsicum](https://www.usenix.org/legacy/event/sec10/tech/full_papers/Watson.pdf) ·
[CHERI](https://cseweb.ucsd.edu/~dstefan/cse227-spring20/papers/watson:cheri.pdf) ·
[NDSS 2025 Deno study](https://www.ndss-symposium.org/wp-content/uploads/2025-284-paper.pdf) · [deno#26839](https://github.com/denoland/deno/issues/26839) ·
[Felt SOUPS 2012](https://cups.cs.cmu.edu/soups/2012/proceedings/a3_Felt.pdf) · [Bonné SOUPS 2017](https://www.usenix.org/conference/soups2017/technical-sessions/presentation/bonne) ·
[JEP 411](https://openjdk.org/jeps/411) · [JEP 486](https://openjdk.org/jeps/486) ·
[Scala capture checking](https://docs.scala-lang.org/scala3/reference/experimental/cc.html) · [Effects as Capabilities](https://dl.acm.org/doi/10.1145/3428194) ·
[Austral capabilities](https://austral-lang.org/tutorial/capability-based-security) ·
[capslock](https://github.com/google/capslock) · [caveats](https://github.com/google/capslock/blob/main/docs/caveats.md) · [capslock on deps.dev](https://blog.deps.dev/capslock/) ·
[cargo-vet](https://mozilla.github.io/cargo-vet/how-it-works.html)
