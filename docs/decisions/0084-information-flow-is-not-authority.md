# ADR-0084: Information Flow Is Not Authority

- Status: accepted
- Date: 2026-08-27
- Supersedes: [ADR-0033](0033-information-flow.md)'s capture-set label model,
  `lethal-trifecta` warning, and transparent-component claim
- Amends: [ADR-0026](0026-interop-components.md),
  [ADR-0038](0038-signature-disclosure.md), and
  [ADR-0040](0040-fip-compatibility.md)

## Problem

Authority and information flow answer different questions. A capture summary says which
operations code can reach. It does not label each value, track an implicit flow through a
branch condition, or prove which bytes reached a sink. ADR-0033 treats capture entries as
data labels and then adds a warning when secret, untrusted, and sink authority coexist.
That warning knowingly fires on correct backup and synchronization programs and has no
in-language “I meant this” answer, contradicting ADR-0047.

The component claim is also too strong. WIT and the Canonical ABI do not preserve Wizzy
labels inside opaque foreign code. A component may retain, transform, and return secret
input; treating its output as independently public would be an unsound endorsement.

Finally, an inferred flow label on a public return is compatibility data even when it is
not written in source. Changing `public` to `secret` can break every caller at its sink, so
versioning only asserted labels does not describe the actual interface.

## Decision

**Authority capture and per-value information flow are separate analyses joined only at
declared sources, sinks, and declassification operations.**

The fixed two-axis flow lattice from ADR-0033 remains:

- confidentiality: `public ⊑ secret`;
- integrity: `trusted ⊑ untrusted`.

Every value has an inferred pair. Ordinary operations join the labels of their inputs.
Control flow raises the program-counter label by the condition while checking values,
writes, returns, and effects in that branch. A source declares the label it produces; a
sink declares the maximum label it accepts. Sending a value above that maximum is an
error at the sink, not a warning about coexistence elsewhere.

`declassify` remains an explicit capability operation. It may lower confidentiality only
when the declassifier and its control path are trusted; untrusted data may neither select
the value to release nor steer whether release happens. The exact rules live in the
normative flow chapter before the capability ships.

There is no `lethal-trifecta` diagnostic. The compiler does not warn merely because a
function can reach sources and sinks. When flow inference is implemented, an actual
forbidden source-to-sink path is a checking error with the path and required
declassification named. Until then, no end-to-end flow theorem is claimed.

### Components

An uncertified component is one opaque flow node. Each output label is conservatively the
join of:

- every value label passed into that component instance that it may retain;
- the component import/source summary declared by its interface;
- the program-counter label at the call.

The component may publish a checked flow certificate that narrows this relation. A plain
WIT signature is not such a certificate. Sandboxing still enforces authority at imports;
it does not substitute for information-flow evidence.

### Public interfaces

Inferred flow summaries for every public item are serialized in the module interface and
participate in `interface_diff` and `diff_certificate`. Source omission remains ergonomic;
it is not omission from compatibility. A written clause is an asserted ceiling/floor that
the compiler checks, but both inferred and asserted facts are displayed and diffed.

The information-flow theorem remains track work. Its evidence class is “not yet
specified” until the formal core contains the value labels, program-counter rules,
declassification, component relation, and surface elaboration. A clean authority summary
or absence of flow errors is not presented as a proof.

## Rationale

The distinction removes both false positives and false assurances. A program may
legitimately hold secret input and network authority; what matters is the particular value
sent. Conversely, a function with a small capture set may still leak through a capability
it was handed. Only value and program-counter labels answer that question.

Conservative component output is the standard sound boundary for opaque code. It loses
precision rather than secrecy and gives certified components a concrete way to recover
precision later. Treating inferred public labels as interface data follows from the caller
failure they can cause, independent of how much syntax an author writes.

## Revisit if

The fixed lattice rejects ordinary programs even with precise source/sink annotations and
robust declassification. The replacement must include those programs and preserve an exact
answer for opaque foreign code; restoring a coexistence warning is not a substitute for
flow analysis.
