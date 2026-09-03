# Design sketches

Programs for language Wizzy does not have yet. They are the design read back as code:
if a decided feature reads badly here, the decision is wrong, not the example
([CONTRIBUTING](../../CONTRIBUTING.md), "design from programs inward").

**They only have to lex.** Several of them use words the language reserved *for these
very features*, so `actor Counter {` and `sql"..."` are parse errors by design
([spec/01](../../docs/spec/01-lexical.md)). Holding them to the current grammar would
mean deleting the sketch the moment its keyword was claimed, which is exactly backwards.
`crates/wizc/tests/corpus.rs` enforces the lexical bar and the two rules below.

**Every sketch names what delivers it.** The second line of each file is a
`// Delivered by:` line naming the accepted records and the roadmap phase. That is what
keeps this directory from becoming a wishlist: a sketch with no record behind it is a
proposal, and proposals go through
[the decision process](../../CONTRIBUTING.md#how-decisions-get-made).

**A sketch leaves when its feature lands.** `03-parallel-requests.wzi` and
`04-resources.wzi` were promoted into `examples/v0.2/` and deleted from here, which is
why the numbering that used to prefix these names had gaps. The names are ordinary
`snake_case` now, like every other file the compiler reads.

| Sketch | What it shows | Waiting on |
| --- | --- | --- |
| [effects.wzi](effects.wzi) | Effect rows in stored function types, the boundary v0.2 drew | ADR-0037 §4 |
| [capabilities.wzi](capabilities.wzi) | Authority as a value handed to `main` and attenuated | ADR-0009, ADR-0039, ADR-0081 |
| [actors.wzi](actors.wzi) | State with behavior, serialized on its own green thread | ADR-0032 |
| [shared_state.wzi](shared_state.wzi) | `Shared<T>`, acyclic by type, visible in every signature | ADR-0032 |
| [http_service.wzi](http_service.wzi) | A service over the standard library's outer ring | ADR-0028 |
| [ai.wzi](ai.wzi) | AI as an ordinary package that declares its own effect | ADR-0008 |
| [tagged_strings.wzi](tagged_strings.wzi) | The use site only: ADR-0064 struck the protocol and recorded no replacement | ADR-0064, then ADR-0024 |

Ordinary effects, structured concurrency, and resources are no longer sketches. They run:
[examples/v0.2/](../v0.2/).
