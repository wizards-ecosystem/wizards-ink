# Contributing to Wizzy

Thanks for your interest in Wizzy! Contributions are welcome, from a one-line spec
defect report to a full implementation phase. Wizzy is early: the v0.1 design is decided
and the Rust implementation is in progress, so the most valuable contributions right now
are:

- **Design defects**: a hole, contradiction, or ambiguity in [docs/spec/](docs/spec/)
  or the [ADRs](docs/decisions/). Open an issue; the best reports include a Wizzy
  program that exposes the problem.
- **Example programs**: programs that stress the syntax or semantics. Examples are
  design tests: if new syntax reads badly in an example, the syntax is wrong, not the
  example.
- **Rust code**: implementation work toward the current phase on
  [ROADMAP.md](ROADMAP.md). For anything larger than a small fix, open an issue first
  so the approach is agreed before you write it.

For substantial design *proposals* (new syntax, changed semantics), read
[How decisions get made](#how-decisions-get-made) first, since Wizzy's process is stricter
than most projects'.

## Getting set up

Install [rustup](https://rustup.rs/). The checked-in
[`rust-toolchain.toml`](rust-toolchain.toml) selects the exact compiler and components used
by CI and releases. Cargo metadata declares Rust 1.95 as the consumer floor, and CI checks
the complete target set on that version separately.

```sh
git clone https://github.com/wizards-ecosystem/wizards-ink
cd wizards-ink
cargo build --locked
cargo test --locked
```

Before opening a pull request, make sure the tree is clean:

```sh
cargo fmt --all
cargo clippy --all-targets --locked -- -D warnings
cargo test --locked
```

CI ([`.github/workflows/ci.yml`](.github/workflows/ci.yml)) runs those three, then runs
the tests again on Linux, macOS, and Windows, because the two backends are gated to produce
byte-identical output and diagnostics are rendered to a fixed width, and neither promise
survives being checked on one platform. It also verifies the crates.io tarballs, the
WebAssembly build, the live RustSec advisory set, and every example through the `wzi`
binary rather than through the library, because that is the path a user takes.
The gates too slow for every push (the generated-program differential, the long soak, and
the self-hosting rehearsal on both backends) run nightly, where time on them buys more than
a slice of every push would.

Code standards, for humans and AI agents equally, live in [AGENTS.md](AGENTS.md).
The short version: fix root causes, no workarounds; comments are rare and short; small
modules, no premature abstraction; unit tests colocated, corpus tests in `tests/`.

## How decisions get made

Every design fork is **decided**, not left open. The rules:

1. **No open questions in the docs.** A doc either records a decision or it doesn't
   ship. "We'll see" is not a design.
2. **Every decision gets a record** in [docs/decisions/](docs/decisions/), numbered,
   dated, `Status: accepted`, stating the problem, the decision, the rationale, and
   what evidence would justify revisiting it.
3. **Decisions are revisitable, not relitigable.** To change one, open a superseding
   ADR that cites *new evidence* (a benchmark, a prototype, real programs that hurt).
   Taste alone doesn't reopen a decision.
4. **Design from programs inward.** A proposal that changes syntax or semantics must
   include example programs before it includes implementation notes. If the examples
   don't read better, the feature doesn't land.
5. **Evaluation criteria** for any feature (from [docs/vision.md](docs/vision.md)):
   human usability, AI usability, compiler inferability, safety, toolability,
   performance, complexity budget, composability, escape hatch. Favor deletion: a
   smaller coherent language beats a pile of interesting ideas.

### Decision record template

```markdown
# ADR-NNNN: Title

- Status: accepted | superseded by ADR-MMMM
- Date: YYYY-MM-DD

## Problem
What fork in the road is this, and why does it matter?

## Decision
One paragraph. Unambiguous.

## Rationale
Why this over the alternatives (name them).

## Revisit if
The concrete evidence that would justify a superseding ADR.
```

## Where a document lives

The repository is the source and the site is a view of it: `site/scripts/stage-docs.mjs`
stages `docs/` one way, under an assertion that every Markdown file is either routed or
explicitly excluded. So:

**A fact with a canonical source in the repository is never restated in an authored page.
It is staged, generated, or bound by a drift test.** Authored site pages carry teaching
prose, navigation, and presentation.

That is why [ROADMAP.md](ROADMAP.md) holds sequence and gates while
[STATUS.md](STATUS.md) holds what is true today, and why the site's CLI reference is
pinned to `wzi --help` by a test rather than kept in step by hand. A second copy of a fact
does not stay true; it just fails quietly somewhere a reader will find it first.

## Doc style

- Specs are normative: "is", "must", "traps", not "could", "might", "ideally".
- Every code sample in every doc must follow every accepted ADR (samples are the first
  test suite the language has).
- Cross-link with relative Markdown links; keep chapters short enough to read in one
  sitting.

## License

By contributing, you agree that your contributions are dual-licensed under
MIT OR Apache-2.0 (see [LICENSE-MIT](LICENSE-MIT) and [LICENSE-APACHE](LICENSE-APACHE)),
without any additional terms or conditions.
