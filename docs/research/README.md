# Research Archive

Deep-research pass over every decided pillar (2026-08-23), run *before* implementation
began. Six parallel investigations, each mandated to **break** the corresponding decision
against current CS research, production-language experience, and community evidence — not
to confirm it. Every crack found was resolved; the resolutions are recorded in
[ADR-0017](../decisions/0017-call-syntax-constructors.md) and
[ADR-0018](../decisions/0018-research-pass-refinements.md) and folded into the specs and
design docs.

| Report | Pillar stress-tested | Biggest findings |
| --- | --- | --- |
| [effects.md](effects.md) | Dial-3 effects, implicit polymorphism, `suspend` | Function types need an effect component at data boundaries; `suspend` must be tracked but never displayed; mocking via capability values, not continuation handlers |
| [memory.md](memory.md) | The RC engine's algorithms and failure modes | Confinement is per *green thread*, not OS thread; drop-guided frame-limited reuse supersedes original Perceus; move-on-unique channel sends; iterative drop |
| [value-semantics.md](value-semantics.md) | Value semantics, slices, closures, generics, traits | inout paths + COW slices solve the view problem annotation-free; escaping closures may not mutate captures (compile error); VM should type-erase, not monomorphize |
| [authority.md](authority.md) | The layered capability model | Convenience functions = ambient authority → modeled as a deniable `ambient` effect; manifests: categories sound, scopes best-effort; approval by diff, never by list |
| [syntax-tooling.md](syntax-tooling.md) | Grammar ambiguities, interpolation, holes, compiler architecture | Struct-literal/if ambiguity (→ call-syntax constructors); leading-dot continuation; Salsa query spine from day one; SARIF as emitter |
| [runtime.md](runtime.md) | Green threads, structured concurrency, VM, backends | Fuel-based preemption (BEAM); Trio cancellation semantics; register VM; insertion-ordered maps; canonical NaN |
| [alignment.md](alignment.md) | All 22 ADRs vs 2026 practitioner surveys + 2025-26 academic literature | 5 clusters strongly aligned, 1 ahead of the field, 2 contrarian-but-gated; 3 named rejection risks and 3 revision-forcing research threads |

Method note: reports were produced by independent web-research agents with full context
of Wizzy's decisions and an adversarial brief. Citations link to primary sources (papers,
language docs, RFCs, postmortems). Where a report's recommendation was adopted, the spec
or design doc is the normative text; these files are the evidence trail.
