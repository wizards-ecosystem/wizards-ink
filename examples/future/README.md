# Design sketches

Programs for language Wizzy does not have yet. They are the design read back as code:
if a decided feature reads badly here, the decision is wrong, not the example
([CONTRIBUTING](../../CONTRIBUTING.md), "design from programs inward").

**They only have to lex.** Several of them use words the language reserved *for these
very features*, so `actor Counter {` and `sql"..."` are parse errors by design
([spec/01](../../docs/spec/01-lexical.md)). Holding them to the current grammar would
mean deleting the sketch the moment its keyword was claimed, which is exactly backwards.
No test reads this directory; the bar and the two rules below are kept by review.

**Every sketch names what delivers it.** Each file carries a `// Delivered by:` line
naming the accepted records and the roadmap phase. That is what keeps this directory
from becoming a wishlist: a sketch with no record behind it is a proposal, and proposals
go through [the decision process](../../CONTRIBUTING.md#how-decisions-get-made).

**A sketch leaves when its feature lands**, promoted into the running corpus and
deleted from here.

| Sketch | What it shows |
| --- | --- |
| [actor_counter.wzi](actor_counter.wzi) | An actor: state only its own functions reach, one call at a time, every call waiting for its reply (ADR-0232, M6) |
| [actor_cache.wzi](actor_cache.wzi) | A crash in an actor reaches the caller as `Err` inside `supervise`; restart is building a new actor |
| [actor_pool.wzi](actor_pool.wzi) | A worker pool whose caller holds the workers, so they serve in parallel |
| [actor_ledger.wzi](actor_ledger.wzi) | An actor holding a resource, closed where its last handle goes |
| [shared_state.wzi](shared_state.wzi) | `Shared<T>`, acyclic by type, in the expert shared-memory module of ADR-0135, landing at M6 |
| [cancellation.wzi](cancellation.wzi) | `task.cancel()` by the scope's owner: an endless producer stopped, an answer within a deadline, the other searches cancelled once one answers (ADR-0233) |
| [ai.wzi](ai.wzi) | AI as an ordinary package that declares its own effect |
| [tagged_strings.wzi](tagged_strings.wzi) | The use site only: ADR-0064 struck the protocol and recorded no replacement |

Ordinary effects, effect rows in stored function types, structured concurrency, and
resources are no longer sketches. They run: [examples/v0.2/](../v0.2/).
