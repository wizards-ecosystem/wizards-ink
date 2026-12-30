# Tooling and the wzi CLI

`wzi` is the one toolchain binary: the formatter, test runner, documentation generator,
and query servers ship with the compiler and read its model directly.

They are part of the language rather than separate projects. This page records what each
command does, the rules every tool follows, and how the toolchain will be distributed. Every
command in these tables runs today unless its row says otherwise;
[the CLI reference](../../site/src/content/docs/reference/cli.md) lists the flags.

## Project, run, check and format commands

| Command | Does |
| --- | --- |
| `wzi new <name>` | Scaffold `wzi.toml` + `src/main.wzi` + `tests/` + the project instruction files |
| `wzi run [file]` | Type-check and execute on the bytecode VM. |
| `wzi check` | Type-check with structured diagnostics. The Wizzy frontend checks the standard-library bodies a project reaches. An error in one fails the check. Toolchain staging runs `wzi check --std --deny-warnings` on the entire standard library. |
| `wzi test` | Run every `test "..."` block; structured results. `--filter <text>` runs the ones whose name contains it, and a filter nothing matches is a failure rather than a clean run of no tests. `--allow` and `--deny-all` gate it exactly as they gate `run`, checked against the tests about to run before any of them starts, because `git clone` then `wzi test` is the ordinary way to run code one did not write |
| `wzi fmt` | Canonical formatting, idempotent, zero config |

`wzi new` claims and tracks the project tree by physical identity, creates every file without
replacement, synchronizes each file and supported directory metadata, and refuses a replaced
root or child directory before writing through it. Failed scaffolds remove only verified
identities they created; concurrent files or directories are retained and named in the failure.

`wzi fmt` has **no options**: one canonical style (the style of this repo's examples).
It computes every requested rewrite before staging any of them. An unreadable or
unformattable member aborts the whole write, and installation uses the same stale-source
check and rollback transaction as `wzi fix`; `--check` runs the virtual half only.
That transaction rejects duplicate physical sources and occupied or duplicate destinations
before moving a source. It locks each source during preflight, uses random create-new stage
and rollback names, rechecks exact bytes and physical identities at every commit boundary,
and installs each stage with a no-clobber link. Cleanup removes only the identity it claimed.
Supported directory metadata is synchronized after withdrawal, installation, and cleanup.
A concurrent replacement is preserved; if its path blocks restoration, the original remains
at the rollback path named by the failure.
`wzi fix` refuses an unresolved symbolic-link source rather than replacing the link itself.
Recursive discovery does not follow symbolic links. An explicitly named source link is
preserved while its canonical target is staged, and aliases of one target are edited once.
`wzi doc --out` publishes through a synchronized create-new stage, refuses symbolic links,
non-regular files, read-only files, and stale physical identities, and never truncates the
previous page in place. A concurrent destination is retained; if it prevents restoration,
the failure names the verified rollback file that keeps the previous page reachable.
An `if`/`else if`/`else` chain is one layout group: all single-expression branches are
inline only when the complete chain fits; otherwise every branch is multiline
([ADR-0108](../decisions/0108-a-conditional-has-one-layout.md)).

## Declared compiler profile

`check`, `fmt`, `fix`, `query`, `serve`, `lsp`, and `mcp` accept `--compiler-limits JSON`.
The value is one JSON object whose fields select the existing `CompilerLimits`
profile. Omitted fields use `CompilerLimits::V1`; every field is a nonnegative
integer no greater than its supported ceiling. Unknown fields, duplicate fields,
non-object values, and unsupported limits are rejected before source loading or
server startup. Other commands retain the default profile and do not accept this
option. No project manifest or environment variable sets compiler limits.

Both compilers enforce all nine fields. They count `work` and `storage` in their own units, so one
request can stop in one of them and finish in the other
([ADR-0177](../decisions/0177-three-kinds-of-compiler-limit.md)); a request that neither stops has the
same answer in both. The guest execution limit `--max-memory` bounds
live bytes during a run. It cannot bound a compiler request's cumulative allocation.

| Field | Supported ceiling | Accounted quantity | Kind |
| --- | ---: | --- | --- |
| `source_bytes` | 134217728 | Bytes in one admitted source | Program |
| `operation_source_bytes` | 268435456 | Source bytes admitted during one operation | Request |
| `modules` | 4096 | Modules in one admitted program | Program |
| `import_edges` | 65536 | Import edges in one admitted program | Program |
| `program_targets` | 128 | Distinct programs one operation admits | Request |
| `work` | 4294967296 | Metered compiler work | Request |
| `storage` | 34359738368 | Cumulative logical allocation bytes | Request |
| `diagnostics` | 1024 | Diagnostics the answer contains | Answer |
| `answer_bytes` | 16777216 | Cumulative prepared answer bytes | Answer |

The kinds are [ADR-0177](../decisions/0177-three-kinds-of-compiler-limit.md)'s. A program limit is a verdict on the sources under
the profile. `modules` counts the prelude. Both `modules` and `import_edges` count the program an entry
reaches, in program order, as [chapter 9](../spec/09-modules.md#program-limits) defines it, so a program over
both is refused for the one passed first on every path. Loading from an entry file stops at the first module
past either limit. A project directory is not one program: request limits bound loading and checking all of
it, and its program limits count what its entry reaches. The entry is the `main` module, or the first source
in sorted order when the project has none, so a file under `tests/` that the entry does not import counts toward
neither. An answer limit counts what the answer contains, on every path. `diagnostics` counts what one
checked program's answer holds, so a request that checks several versions or programs, as `wzi fix` can,
counts each answer alone, and an authority transition counts each version it returns alone. When a check ends,
its count is set to exactly the diagnostics its answer shows, by the same definition the answer is rendered
from, and its phases charge that same set as they run, so a cold check whose answer fits the limit runs to
completion. A speculation is charged no answer limit. An editor query's reading of text it
does not publish is one: a candidate check for a completion, a fill or a rename, the lexing of a prefix or of
the head before a member access, and an unsaved edit read for its imports. An `impossible` prefix verdict is
charged for the one diagnostic its argument holds, and a REPL entry is charged for the diagnostics and bytes of the
rejection it gives, not for the attempts it discards. What an accepted entry prints, a panic report and an
execution error are the guest program's execution output, given after the compiler's answer is published,
and no answer limit counts them. A reply that merges several answers, as an editor's publication after an edit
to a module two programs share does or an authority transition's two versions do, is bounded by
`answer_bytes`. A request limit
measures what this request really does: it is never a verdict and never cached, so an editor and a
cold `wzi check` under one profile report the same verdicts and diagnostics and can differ only in
whether a request stops near such a limit.

A stop's message names the field and its declared value, and its JSON form also carries the whole
profile. Its code says the kind: `compiler-program-limit` means change the program, `compiler-answer-limit` means ask for
less or declare a higher limit, and `compiler-budget-exceeded` is about this request. A count too
large for the compiler's own integers, such as a table index past `u32`, also stops with
`compiler-budget-exceeded` and names no field, because no declared limit was passed; a charge that
overflows `u64` while adding to a metered field names that field. One charge that passes several limits names an answer limit first.

In stage 0 a thread charges `work` and `storage` from an allowance it draws from the request's meter: at most
1,024 work units and 65,536 storage bytes, and never more than the limits leave. A refusal therefore
falls on the same charge and names the same field as it would if every unit went to the meter, and
the usage a request reports, stops at or publishes with is exact. A cancellation, or any stop raised on
another thread, is seen at the request's next poll or within one allowance of its charges
([ADR-0219](../decisions/0219-a-request-meter-is-charged-in-thread-local-batches.md)).

In the Wizzy driver one [meter](../../compiler/src/meter.wzi) holds what a request has left. Reading a
source text pays, by its bytes, for every pass that is linear in it: lexing, parsing, formatting and
outlining. An editor question pays for one pass over the open programs and for each effect a function
of them may have. The checker, the ownership and effect passes and the solvers behind them charge
inside the loops that can outgrow the source. A refused charge refuses every later one. The
stage it falls in, which is declaring, checking bodies or one analysis of checked bodies, gives up its
remaining loops and reaches its end, a type it can no longer build is the failed type, no later stage
starts, and the driver answers with the stop. Equal requests in equal states
charge equally.

Storage accounting measures cumulative logical allocation, not resident memory.
The [accounting record](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/compiler-budgets-2026-09-06.md) defines the
units and explains memoized charges. `check` includes its diagnostics and complete
human, JSON, or SARIF report in one operation. `fmt` and `fix` prepare the complete
report before publishing source edits. The answer budget includes both output
streams; a refusal message is outside the budget it reports.

Servers retain the selected profile for their lifetime and create a fresh budget
for every compiler request. A budget refusal preserves the previously published
program and leaves the connection available for later requests. MCP applies the
profile to both supported protocol eras; LSP cancellation still stops the affected
request under that same profile. Compiler limits do not replace wire framing limits,
execution limits, or filesystem authority.

`wzi query` uses the selected profile twice, with separate budgets for opening the local
source and answering the question. Only the latter prepares an answer for output.

Fresh request budgets are not lifetime storage budgets. Every shared query service also
admits its complete prospective resident state before publication: at most 128 program
targets, 4,096 module occurrences across active and spare versions, 256 MiB for the
target paths and each retained module's name, path and source, 4,096 buffers, and 256 MiB of aggregate
buffer identity/source text. These fixed protocol limits do not vary with
`--compiler-limits`. Refusal discards the staged service spare and preserves the published
workspace; closing a document or replacing both retained versions with smaller snapshots
releases capacity
([ADR-0154](../decisions/0154-persistent-frontends-bound-state-before-publication.md)).

## Callable facts in queries and editors

Hover, symbols and hole fits carry a `callable` object when the selected item is
callable, and `null` for other items. The compiler produces these facts from the
checked target. The service and MCP return them as data; LSP renders them in hover and
completion documentation. `wzi effects` retains its per-function fields with the same
meanings.

| Field | Meaning |
| --- | --- |
| `inferred` | Ground authority the implementation can reach |
| `declared` | The known written authority ceiling, or `null` when none is available |
| `reserved` | Declared authority beyond the inferred exercise |
| `behavior` | Derived facts such as `state`, `suspend` and `terminate`, separate from authority |
| `unknown` | The summary is incomplete; reported inference and behavior are known lower bounds |
| `origins` | Nominal authority origins and their capture provenance |
| `sources` | Where each effect enters the callable's own text, each `{effect, kind, name, reason, via, line}`: a `call` of `name`, an `argument` passed to `name`, which calls it, the `close` of resource `name` because the callable `owned` it, `borrowed` it `inout` and would close it on a panic, or made a `handoff` to the call `via`, the `contract` of the `binding` or `component` member it wraps, the end of a `scope` that started a task, a `supervise` that waits for its body, or a `retained` function value it returns, stores or passes on; a source of possible suspension has `behavior: "suspend"` in place of `effect`; one entry per distinct source at its first line, with the effect as it entered, where `inferred` is canonical (`fs` covers `fs.read`); `ambient` is a declaration and has no source, and a callable of another package has no `sources` ([ADR-0243](../decisions/0243-wzi-effects-says-where-each-effect-enters-a-function.md)) |
| `forwards` | Parameters whose authority the callable forwards |
| `cleanup_forwards` | Type parameters whose structural cleanup the callable may run |
| `evidence` | The foreign reaches of the callable, each `{class, via}`: the set of [ADR-0197](../decisions/0197-evidence-is-a-set-a-wrapper-cannot-shrink.md), joined through calls; an empty array means `checked` |
| `row` | For a value of function type, the rule its type's row follows where the type is written: forwarded in a bare parameter, authority-free elsewhere when bare, written, or inferred in a body; absent for a declared function |

An empty `inferred` list with `unknown: true` does not establish authority freedom.
An empty `behavior` list does not establish non-suspension when facts are unknown.
Forwarded authority and cleanup remain part of the callable's contract; a ground list
alone does not describe a callback's effects. The [effects model](effects.md) defines
the complete summary.

A value of function type reports its row's authority as `declared`, what a call may
exercise, and keeps `unknown: true`, because which function it holds, and so what that
function captured, is not known where the type is all there is.

At a resolved call, the facts belong to the selected overload. An ambiguous function
name, stored callable or unknown interface implementation retains uncertainty instead
of borrowing a convenient function body's summary. Builtins use their checked metadata.
The existing completion and hole-fit candidate selection is unchanged; these facts do
not turn it into a complete overload search.

Symbols and hole fits also expose `required`, the authority used to admit that
candidate. This is distinct from `callable.inferred`: an authority-free hole rejects
a public function reserving `io` because admission uses its ceiling, even when its
current body does no I/O. Newly exercising that headroom changes inference; widening
the public ceiling changes the compatibility promise
([ADR-0034](../decisions/0034-effect-versioning.md)). The current
[capability report](authority.md#layer-4-manifests-computed-never-promised)
uses the same callable facts for each source-located declaration, alongside separate
inferred requirement sets for the entry, loaded public functions and test blocks. The
serve and MCP `capabilities` operation returns that report for the program containing a
`file`, and `wzi capabilities --json` prints the same structure, so every client reads
`inferred` and `declared` as separate fields. Each declaration also prints an `Evidence`
line, `checked` unless it reaches foreign code, and `wzi capabilities --explain-evidence`
prints what each class checks. Installed-package updates are audited by the
install diff and `wzi audit` ([chapter 14](../spec/14-packages.md#the-install-diff)).

The `suspend` fact describes possible suspension, not a measured wait. A task may yield
at a fuel checkpoint without parking, and a synchronous host callback may take time
without a `suspend` fact. These queries do not promise a wall-clock latency bound.
Compiler-budget, cancellation, allocation and invalidation failures remain typed query
failures; no partial callable result is published after refusal.

## Comparing authority before an edit

`wzi authority-transition FILE REPLACEMENT --before-line N --before-column N
--after-line N --after-column N` compares a selected function with the candidate in
`REPLACEMENT`. Both positions must select the function's declaration name; CLI lines
and UTF-16 columns start at one. The replacement is analyzed without writing either
file or publishing a new session revision. `--json` returns the complete structured
report. This source comparison is `implemented`; installed-package update auditing
remains later work. A successful CLI exit means a completed query report; it does not
approve the edit or establish that the candidate checks. Invalid and unassessed
candidates remain explicit in that report.

The compiler binds the answer to the entry, edited file, exact base revision,
replacement text, both byte offsets, and other loaded sources and their revisions. The shared serve/MCP operation is
`authorityTransition`; its positions use zero-based UTF-16 coordinates. These clients
consume the same compiler result. Its required `expectedRevision` is an unsigned
64-bit revision; a stale revision fails before candidate preparation. There is no
separate LSP operation.

The admitted comparison keeps imports, declaration membership, non-authority headers,
visibility, types and interfaces fixed. Function bodies and authority declarations
may change. A changed import, renamed or deleted function, header change, arbitrary
call-site selector or uncertain correspondence produces an explicit unassessed result.
This is an authority comparison, not a complete API-compatibility certificate.

| Result | Meaning |
| --- | --- |
| `exercise` | Added and removed nominal authority in the inferred ground set |
| `ceiling` | Added and removed nominal authority in the effective bound: the written clause when present, otherwise inference |
| `forwarding` | Changes to parameter positions whose callable authority is forwarded |
| `cleanup` | Changes to type-parameter positions whose structural cleanup can run |
| `nonescaping` | Changes to actual `fn` parameter positions inferred to keep their captures within the call |
| `behavior` and `provenance` | Changed behavior facets and capture origins |
| `public_compatibility` | The interface verdict (below) of a public function's effective ground-authority bound, `unassessed`, or `not-applicable` for private functions |

Nominal authority records its owning module and source, so equally spelled effects
from different owners remain distinct. Adding an effect namespace member can widen a
bound even when its printed `uses` clause stays the same. Newly exercising existing
public headroom changes inference; widening the public bound is `clause-breaking{effect}`.
Forwarding and cleanup changes are reported separately; this classification does not
certify compatibility of full callable rows.
For a valid, complete admitted pair, the overall result is `noChange` only when every
reported axis is unchanged, `audit` for increased exercise inside an unchanged bound,
and otherwise `changed`. An unassessed pair never receives an overall no-change or
compatibility assurance.

Each snapshot retains its check outcome, diagnostics and inference completeness.
Known lower bounds remain visible when inference is incomplete; an apparent removal
then does not prove an authority decrease. Invalid clauses cannot authorize a
headroom claim. Budget, cancellation, allocation and stale-revision failures remain
typed operation outcomes. Every exit discards the candidate; no incomplete comparison
is published after an operation refusal.

## Interface queries

Five catalogue queries, served identically by `wzi serve` and `wzi mcp`, and by the matching
`--json` commands for the first four, read the public contract of a checked program
([ADR-0193](../decisions/0193-interface-queries-carry-every-public-clause.md),
extending [ADR-0034](../decisions/0034-effect-versioning.md) and
[ADR-0040](../decisions/0040-fip-compatibility.md)). A program with error diagnostics has no
interface: the query answers a structured error naming the side.

| Query | Command | Answers |
| --- | --- | --- |
| `publicInterface` | `wzi interface` | Each `pub` item with the signature `wzi doc --json` renders (generic bounds and parameter defaults included), a function's declared `uses` ceiling and inferred `fip` clause, each `pub effect` as an item of kind `effect`, each public conformance as an item of kind `conform`, and every item's `def_hash`. |
| `interfaceDiff` | `wzi interface-diff BASE FILE` | One verdict and, per changed item, the clause that moved (`item`, `signature`, `bounds`, `default`, `uses`, `fip`) and its direction. |
| `diffCertificate` | `wzi diff-certificate BASE FILE` | A bound, never a proof: *this diff cannot perform effects outside {...}, and no public signature changed* (or how many did). The set is the inferred authority of every function that is new or changed: its `def_hash`, the declarations its calls resolve to, or its inferred authority differs, so rebinding an import changes the functions that call through it. A hole or unresolved call in one of them, or a parameter it forwards a call through, leaves the diff without a bound, and the sentence says which. |
| `versionCheck` | none; `wzi publish` makes the check | `base`, `file`, the `previous` version and the `proposed` one: the diff when the bump is large enough, else the `error[mislabelled-version]` refusal with the changed items, the version required and the certificate sentence. |
| `defHash` | `wzi def-hash` | The `sha256` of every declaration's canonical formatted text, private ones included, tagged `scheme = "fmt-1"`. |
| `graphHash` | `wzi query graphHash --file PATH` | One `graph-1` SHA-256 for canonical module source, checked non-host declarations and their resolved function calls and references in the program. |

`def_hash` formats the declaration alone with the one canonical style, so reformatting
never changes it and any edit to the declaration (a comment inside it included) does. A change of
canonical form is a new scheme, never a silent change of hash. It serves caching and memoization and is not the
storage model. A compiler-derived conformance has no text of its own, so its hash is that of the type
declaration it is derived from. Each item generated by a `binding` or `component` carries the hash
of that whole declaration, including its foreign contract.

`graphHash` changes when a callee or another checked declaration changes. Combine it with the
toolchain identity and external inputs when caching a whole-program test result. It does not
identify one declaration or promise equivalent behavior for two programs with different inputs.

Items are compared as a resolved model, never as the text they print: a type is a module-qualified
name with its arguments, an effect a declaring module and a path, a generic parameter its position and bounds,
a parameter its label, mode, type and default. Two types spelled alike in different modules differ, and the
printed signature is only how a change is shown. The module, kind and name identify a declaration
or a family of overloads. If either revision has multiple public overloads, the checked first
parameter type pairs them across revisions. A single declaration in each revision can change
that parameter and still compare as one signature. Each changed overload counts once in a
certificate, even if several clauses moved. Renaming a module removes and adds every item.
A conformance is a
public item when both its type and its interface are `pub`, whether written or derived (`import std.json`
derives `Json` for each `pub` type of the importing module), and is identified by its conforming type,
interface and arguments, so removing the import is a removal.

The verdict is one type, shared with `public_compatibility` above:

| Verdict | A `pub` change | Version it needs |
| --- | --- | --- |
| `additive` | A new `pub` item, effect or conformance, or an item made `pub` | minor |
| `compatible` | A narrowed `uses` ceiling, a dropped bound, a default added, or a change that leaves every clause alone | patch |
| `clause-breaking{effect}` | A widened `uses` ceiling | major |
| `breaking` | A changed signature, a bound added, a default removed or changed, a removed item, effect or conformance, or an item made private | major |

A ceiling is widened when, with its undeclared namespaces expanded to the effects declared below them, it
names an effect the earlier ceiling does not: the rule `wzi authority-transition` applies, and
`public_compatibility` is `interfaceDiff`'s verdict for that one function, so a new `pub effect cache.write` widens
`uses cache`. Moving a function between `pub` and private changes its header, so `authority-transition`
leaves it `unassessed` and only `interfaceDiff` judges it. `clause-breaking{fip}` is the slot for the day `fip`
can be asserted. The assertion spelling stays reserved, so in M2 an inferred `fip` change appears in
`interfaceDiff` as a displayed delta with no verdict of its own and never sets the verdict. Flow labels and
refinement clauses join the interface when the language gains them.

`fip` is inferred in checking before any backend is chosen: a function is `fip` when it and
everything it calls build no heap value and it has no unresolved call, so it is the
allocation-free subset of what ADR-0032 describes. The checker has no earlier memory analysis to ask: the
memory engine of [memory.md](memory.md) decides copies and reuse in the emitted code of a backend. The effects
walker therefore counts a constructor, a closure, a range a `for` does not simply count through, an interpolation, a map index, a `for` over a map (a
tuple per entry), a default argument that builds a value (at each call that omits it), and any builtin that builds a
value or grows storage: the built-in rows in `crates/wizir/src/language.toml` that say `allocates`. `wzi effects` and `wzi doc` show the
clause beside the `uses` clause.

`wzi publish` makes the same check, `wizc::api::check_version_bump_with_request`, against the greatest version
below the new one that the registry lists, and refuses with the same `error[mislabelled-version]`
([chapter 14](../spec/14-packages.md#a-release-is-held-to-the-one-before-it)).

## Prefix typability

`prefixTypability` answers whether the bytes of a file before a position can still
extend to a program the batch checker accepts, when a completion may only append a
suffix. The prefix is immutable; every other source, the import graph, the session
revision and the declared compiler profile stay fixed, and the answer names the sources: its
`scope` carries the entry, the file, the byte offset, the file's revision and every
loaded source with its revision. The serve and MCP operation takes `file`, a zero-based `line` and Unicode scalar `column`, and
a required `expectedRevision`; a revision the session has moved past fails with
`compiler-invalidated` before any candidate is prepared. An editor client that sets
`capabilities.experimental.wizzyPrefixTypability` to `true` in `initialize` receives the
same answer as a `prefixTypability` field on every `textDocument/completion` result,
computed at the session's current revision. Other clients receive no field and pay for
no candidate checks; a non-boolean value is refused at initialization.

| Verdict | Evidence |
| --- | --- |
| `possible` | `witness`: a suffix that, appended to the prefix, gives a program with no diagnostics of any severity, no `???` and no other recovery construct |
| `impossible` | `argument`: a diagnostic inside the prefix and the reason no suffix removes it |
| `unknown` | `reason`: the limit the query met |

The admitted fragment is a position strictly inside a function or `test` body whose item
header parses, in a module whose imports resolve and all precede the position. Outside
it the answer is `unknown` with that reason. A prefix that contains `???` is `unknown`,
because no witness may contain a hole.

The witness search is structural. It closes every construct the prefix leaves open
(strings, interpolations, parentheses, brackets, blocks and match arms) and fills three
kinds of slot: the operand left dangling at the end, each block's tail, and a catch-all
arm. A slot takes nothing where a block's tail needs no value, a literal for `Int`,
`Float`, `Bool`, `String`, `()`, `List` and `Option`, or the first exact fit. A tail is
dropped where the prefix's last expression already supplies the value, and an arm where
the match does not need it. Each prefix binding left unused gets `let _ = name` at the
innermost block tail it is visible at; a binding visible only at the dangling operand,
such as one a match arm's pattern binds, fills that operand when its type is the
operand's type. The completion becomes the witness only if the batch check accepts it
cleanly; otherwise the answer is `unknown`.

Two plans supply the slot types. When the published program has no diagnostics and no
holes, the search predicts them from it: the published type of the expression that
starts where the operand dangles, of the block opened where each open block was opened,
and of the `match` whose arms are open; a prefix binding counts as unused when no name
before the position resolves to it. That completion is checked first. When nothing is
predicted (the published program is not clean, a slot has no published counterpart, or
its type has no literal) or the batch check rejects the prediction, the search checks a
skeleton with `???` in every slot and plans from it: each hole's expected type, with
fits ranked only for a hole no literal fills, and the `unused-binding`, `unused-result`
and unneeded-arm diagnostics the skeleton reports. A skeleton plan that renders the
rejected completion is not checked a second time, so a search checks one candidate when
the prediction holds and at most three otherwise. Every candidate is prepared against
the published revision on the session database and reuses every unchanged definition's
inference results; a skeleton that reports an error also re-runs effect analysis, which
reuses results only on programs without errors. A witness establishes typability alone,
never termination, useful behavior or intent.

The negative argument is lexical. A diagnostic outside every string, whose span ends
before the prefix's last newline, and whose rule rejects the text wherever it stands
(`no-semicolons`, `no-increment`, `no-decrement`, `no-block-comments`,
`no-path-colons`, `invalid-character`, `hidden-character`) cannot be removed by an
appended suffix, because lexing proceeds left to right. Every other diagnostic leaves
the answer `unknown`; an exhausted search is never an argument. Budget, cancellation,
allocation and stale-revision refusals keep their typed outcome, and no verdict is
published after one. Each candidate is prepared on the session's database and dropped,
so the published revision is unchanged. The query, its four answer classes and its
refusals are `implemented`. They were `tested` on the typed-hole site program and a truncated
module of the self-hosting rehearsal until the test cut of 2026-11-14, and no retained test
queries them now.

Common `unknown` answers have a mechanism behind them: a non-public function whose
`uses` clause the prefix does not yet exercise is a `dead-effect` diagnostic, and a
module whose later declarations other sources use leaves those sources with diagnostics
once it is truncated.

`contextFor` carries the position facts that bear on such a completion, each with a
`state` of `known` or `unknown` and a `reason`:

| Field | Source |
| --- | --- |
| `authority` | Capture provenance of the enclosing function's or test's effect summary; `unknown` while a hole or unresolved code leaves it a lower bound |
| `ownership` | Each linear binding in scope as the linear checker's walk holds it on reaching the position: `live`, `partiallyMoved`, `moved`, `maybeMoved` or `borrowed` through `inout` |
| `cleanup` | What scope exit owes each still-owned binding: `close`, `structural` for remaining linear parts, or `conditional` when it is moved on some paths only |
| `suspension` | `admissible`, since no current context requires non-suspension, or `unknown` outside a body |

Linear checking runs only on a program without errors, so a checker error anywhere, or a
syntax error in the enclosing body, makes `ownership` and `cleanup` `unknown` with no
bindings listed.

## Runtime observations

`wzi run [file] --observations <directory>` writes `observations.json` and
`summary.txt` alongside the run. Guest output stays on its ordinary streams. The
directory must be an ordinary directory, and neither report may already exist.
Choose a fresh directory for another run. The option creates the final directory
when its parent exists; it does not replace an earlier report.

The JSON report contains the admitted source text and module identities, backend,
seed, call-depth profile, collection limits, events, aggregates and guest outcome.
Each event identifies its task generation and source span when available. An absent
source has an explicit reason. The human summary groups the same events by task,
source location and event category; its source line numbers are one-based. A row
without a source location names the reason instead: `<host entry>`,
`<runtime transition>` or `<source metadata refused>`. A wake or
queue event can name the frame that triggered another task's transition.
`interval.origin` names the earlier park or queue site. Human interval aggregates
use the end event's site.

| Observation | What it establishes |
| --- | --- |
| Quantum yield | Fuel exhausted and execution returned to the scheduler |
| Park and matching wake | A task waited for a join, scope or channel; task generation and wait instance identify the interval |
| Queue and resume | A runnable task spent an interval in the ready queue |
| Abandoned wait or queue entry | The interval ended without its ordinary wake or resume |
| Cancellation or scope-failure checkpoint | Delivery was clear, deferred by cleanup, or delivered |
| Crossing | A committed send, a spawned task's capture, or a task result moved or was copied to another task ([memory.md](memory.md#cost-model)) |
| Copy-on-write separation | Shared storage was copied by a write that found it shared. `elements` counts what the new storage received (values, map entries, set members, or bytes for `Bytes`); the site is the instruction that copied ([memory.md](memory.md#cost-model)) |
| Host callback begin and end | A guest-facing I/O, filesystem, clock, process, entropy or secret-draw operation returned, returned an I/O error, or unwound with a panic |

Host events identify the operation without retaining its arguments or results.
Driver setup, finish, scheduler choices and passive effect-trace queries do not
create host-operation intervals; actual scheduling transitions have their own events.

The VM exposes these categories, and the CLI runs the VM. Native code reports only
foreign calls. Separations are recorded only while the observed machine executes an
instruction; another VM on the same thread, even one running inside an observed host
callback, contributes none.
A native or component call is recorded as `foreignBegin` and `foreignEnd` with its boundary
(`native`, `component`, or `dirty` for each entry a callback makes under it), and the driver's
answer to a native call is a `native` host interval.

CLI reports use a monotonic observation clock independent of the guest clock and
effect trace. Their durations include instrumentation overhead and describe this run.
Library simulations can instead report logical event order, which is not elapsed
time. A host callback interval does not establish guest parking.

The collector admits at most 1,048,576 source bytes, 1,024 sources, 65,536 events,
1,024 task records and 4,096 aggregate rows. Each serialized output is limited
to 16,777,216 bytes. Source accounting includes names, paths and text. These are
fixed CLI limits; the library collector accepts explicit limits. Every category shares
the event limit, and a copy-on-write separation is one event each, so a loop that
separates on every iteration can reach the limit by itself and stop collection for every
category.

Capacity or allocation refusal stops collection while guest execution continues.
Reports retain the refusal, observed and omitted counts, and intervals unclosed in
the retained event prefix. Those intervals do not describe remaining guest tasks
after collection stops. Incomplete collection is not evidence that later events did
not occur. Serialization or publication failure is reported separately from the guest
outcome. Each file is published without replacement, so a failure after JSON
publication may leave that JSON report beside an absent or concurrently created
summary. A successful guest
with a publication failure gives the command a nonzero exit status; the message
preserves the guest exit status.

The comparison of enabled and disabled runs for effects, scheduling, streams, outcomes,
cleanup and value costs, including refusal and abnormal exits, is `implemented`: the tests
that made it left with the test cut of 2026-11-14, and the one retained CLI test runs
`--observations` and checks who can read the files. None of this establishes application
correctness, complete execution coverage or a quantitative latency guarantee.

## Declared execution profile

[ADR-0137](../decisions/0137-call-depth-is-a-declared-execution-budget.md) specifies one
host field, `max_call_depth: u32`, on explicit run/test/native entrypoints and
`--max-call-depth N` on run, test, simulation/replay and REPL. It is a nonnegative decimal
`u32`; invalid or unsupported settings are host configuration refusals before execution.
Check, format and compile do not consume it. Existing convenience entrypoints select
65,536, exactly like an explicit default. Every value from 0 through 65,536 must be
supported; larger values may be supported, without clamping, environment overrides or
backend-dependent defaults. The [G-027 implementation](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/guest-depth-runtime-2026-09-05.md)
supports exactly 0 through 65,536, with typed host profiles and the CLI option on current
`run`, `test` and `repl` commands. Simulation/replay uses its host API. The test command
owns the current fault-matrix surface; there is no standalone simulation or replay CLI
command. [STATUS.md](../../STATUS.md) states what holds today.

[ADR-0228](../decisions/0228-every-register-has-a-type-at-every-instruction.md)
adds `--max-memory N` to `wzi run`, `wzi test` and `wzi repl`. Supply a decimal
byte count from 0 through 2,147,483,648. The default is 2 GiB. Tasks share
the execution's limit. Each selected test has a new account. A REPL keeps
the account while saved values live between entries. Replay requires the
same limit. A refused allocation reports `guest-memory`, the limit and the
attempted live byte count. The [runtime description](compiler-architecture.md#calls-ownership-and-suspension-in-native-code)
lists the allocation paths currently covered.

A REPL entry charges one root while active;
saved locals hold no permit between entries. Failure cannot resume a partially executed
call, and saved-main rollback/ownership rules remain. Host/JSON output exposes typed
`resource-limit` with the payload and human rendering of [spec/07](../spec/07-errors.md#guest-call-depth-budget),
through the existing abnormal carrier; text failure fields may remain compatibility
projections. Simulation/replay binds the immutable limit and refuses a mismatch. Starting
over with another limit is an explicit fresh host operation, never hidden replay.

## Test coverage and fault matrix

`wzi test --coverage` runs the selected tests on the VM and reports execution at bytecode
instruction and branch sites mapped back to source spans. It also reports the compiler's
eight declared failure kinds: `tryPropagation`, `panic`, `assertion`, `hostError`,
`cleanup`, `cancellation`, `resourceLimit`, and `childTaskFailure`. Each summary separates
declared, consulted, and failed sites. Actual host requests and outcomes, cleanup entry and
completion, unfinished bodies, and failures whose compiler-declared origin could not be
matched remain explicit. Coverage does not use line visitation. A cleanup failure is
not a ninth kind: it is the `cleanupFailed` observation that fails its `cleanup` site,
and the cleanup record keeps the failure message. JSON names every declared site with
its span and counts. Human output prints the seed and, for each kind, the source lines
of declared sites whose failure path never ran; sites in the prelude or without a source
span are counted rather than listed. Incomplete cleanup is printed as a coverage failure.

`wzi test --fault-matrix` first runs each selected test through `ProductionDriver`, so the
ordinary run can perform its authorized host effects. It then runs a separate simulated
matrix: one fresh baseline followed, if it succeeds and its replay completes, by one case
for every fallible host occurrence recorded in that baseline. Every case is replayed
independently with the recorded seed and compares the complete guest facts: test failure,
output streams, host
occurrences, files, input, time, scheduling decisions, effect trace, requested exits,
quota, refusal, and coverage. The injected failure is a `PermissionDenied` host error.
A case is `uncovered` when the injected failure left the test passing with the
baseline's stdout, stderr and requested exits, so no assertion, panic or output
distinguishes it. Uncovered cases are reported for review, in JSON and in the human
case list and per-test count, and do not fail the command. Human output also prints each
incomplete case's reasons and any replay divergence. `--simulation <path>` supplies the
matrix's initial JSON
world; it does not configure the ordinary run. Its supported fields are `files`,
`directories`, `links`, `readOnly`, `roots`, `terminals`, `stdin`, `env`, `args`, `processes`, `nowMs`, and `signals`. Unknown or duplicate fields are
refused. Its working directory is `/`, so `data/a` and `/data/a` name one file. `--matrix-steps-per-phase N` sets separate ordinary-execution and
shielded-cleanup quotas from 1 through 100,000,000; the default is 1,000,000 for each
phase.

One request also bounds all selected simulated matrices together. Baselines and
independent replays consume the same cumulative instruction allowances; a baseline
does not consume an injected-case slot.
When the remaining aggregate allowance equals the per-phase allowance, exhaustion
keeps the existing per-phase refusal. A subsequent simulated execution can then
encounter a zero aggregate allowance.

| Option | Default | Accepted range | Bound |
| --- | ---: | ---: | --- |
| `--matrix-max-cases N` | 256 | 0..4096 | Injected case/replay pairs across selected tests |
| `--matrix-total-steps-per-phase N` | 64000000 | 1..1000000000 | Cumulative instructions, independently for ordinary execution and shielded cleanup |
| `--matrix-report-bytes N` | 67108864 | 1..268435456 | Logical retained matrix payload bytes |

These bounds are `implemented` admission limits for the test harness. They do not
change guest call depth, execution profiles or the ordinary production test run.
Invalid bounds are rejected before guest effects. Exhaustion stops later simulated
matrices, retains completed ordinary results and any admitted matrix prefix, and
reports one typed refusal. Remaining target coverage is unknown when baseline
discovery or retention did not complete. A zero-case quota permits a complete matrix
only when its baseline has no reachable injection target.

Logical payload counts each report shell and its owned text and collection elements,
including worlds, source identities, failures, streams, host requests, recording
copies, replay facts and publication violations. Admission precedes retention or a
new report-owned copy. The unit uses the current target's type sizes and UTF-8 lengths;
it excludes spare capacity, allocator and tree-node overhead, rendering buffers,
ordinary results and peak live simulation/guest storage. It is not a host-memory or
serialized-output bound. The fixed request wrapper and one fixed refusal envelope
are excluded. The envelope owns no variable-sized payload; nested reports and
interrupted facts in the wrapper are charged separately. A one-byte budget can therefore
return ordinary results with zero retained matrix payload and an explicit refusal.

Both observation modes run on the VM. `--simulation` and every `--matrix-*` option
require `--fault-matrix`. Human output adds coverage and case summaries. With `--json`,
an executed test run produces a schema-version 2 object containing `backend`, `seed`,
`executionProfile`, the unchanged ordinary `results`, `coverage`, and `matrices`.
`matrixUsage` records cumulative instructions, case counts and logical payload;
`matrixRefusal` carries the single terminal refusal, when present. `matrixInterrupted`
retains an interrupted case's real facts only when their payload was admitted. It is
not a completed case or a successful publication assessment. Coverage-only observed
JSON has these three fields null. Ordinary unobserved JSON remains the existing
results array, without an observation envelope.
Configuration and compilation refusals retain their command-level error forms. Incomplete
cleanup, an origin mismatch, an incomplete matrix, or an ordinary test failure makes the
command fail.
Each simulated case retains its typed guest failure. Human output renders its message,
source location and stack through the ordinary failure renderer; JSON keeps the structured
failure in the case's `facts.failure` field. An injected-case assertion or panic can be an
expected response to the fault, so it does not by itself make execution and replay
incomplete or fail the command. A test's ordinary assertions can state an application
invariant, and their fault-case failures remain visible for review.
The matrix retains post-fault file changes but marks publication `unassessed`: no generic
CLI run has a program-specific contract that says which writes a failed operation may
publish. Library callers can supply a publication assessor over the recorded case facts;
its violations make the case incomplete while successful execution and replay remain a
separate result. An assessor is never called on incomplete execution/replay facts.
With neither observation flag, selection, scheduling, output and failure behavior
stay on the ordinary test path.

## Fix, query and inspection commands

| Command | Does |
| --- | --- |
| `wzi fix` | Apply compiler fix-its and semantic canonical-name migrations as one project transaction. |
| `wzi effects [path]` | Effect tree of a module/function, with each function's inferred `fip` clause. |
| `wzi explain <code>` | Long-form explanation + examples for a diagnostic. |
| `wzi levels` | The language levels this toolchain reads, the current one first; `--json` gives `current`, `previous` and `supported`, which a release reads instead of naming its levels by hand. |
| `wzi query <question>` | Ask about saved source and receive the same answer as `wzi serve`, as one JSON value. `--help` lists the questions and arguments. |
| `wzi serve` | The query service over stdio: one JSON object per line. |
| `wzi lsp` | The Language Server Protocol, over the same queries. |
| `wzi mcp` | The Model Context Protocol, over the same queries. Confined to `--root` (the current directory by default): its client is a model, and a model reading a repository can be steered by what it reads, so a path outside the root is refused rather than opened. |
| `wzi skill` | `install` writes the embedded skill to `.claude/skills/wizzy-language/` (`--claude`), `.agents/skills/wizzy-language/` (`--codex`), or `--to DIR`. With no flags it infers which agents to install for from `.claude`, `.agents` or `.codex`. It prints every path it writes and refuses differing files without `--force`. `show [FILE]` prints an embedded file and defaults to `SKILL.md`. `wzi mcp` serves the same files under `wizzy://skill/`. |
| `wzi doc` | Render the `///` docs of a program's `pub` items to one self-contained HTML page; `--private` for the rest too, `--json` for the same items and the program's diagnostics as data. |
| `wzi repl` | Interactive session on the VM. Takes `--allow` and `--deny-all`, applied to every entry before it runs. A name written again takes the name over, and what held it keeps its value under a fresh one, which is the session's one rule of its own, and the reason `:source` stays a file that does what the session did. |
| `wzi merge` | The semantic merge driver for `uses` clauses (rule 4 below). |

`wzi query holes` opens the working directory as a project. `--file PATH` alone opens an
entry file and its imports, and `--root DIR` opens a whole project. For a position query
with `--root`, pass `--file` relative to the working directory or as an absolute path.
`--line` and `--column` are one-based, as in the human output of `wzi check`, and count
Unicode scalar values for columns. Positions in its JSON answers remain zero-based.
Queries use saved source and cached packages. Use `wzi serve` or `wzi mcp` to reuse an
open program or query unsaved source via `edit`.
For `fits` and `holes`, `--brief` omits `in_scope` while preserving each location,
expected type, allowed effects and ranked candidates.

MCP source reads are relative to one retained root directory. Relative symbolic links may
name another location inside that root; absolute links and links that escape it are refused
because they introduce authority from outside the retained directory.

The REPL persists `main`'s logical local values, not bytecode temporaries or the reference
cells an execution happens to need. Every accepted entry checks the accumulated file again,
infers and writes generated `main`'s canonical `uses` clause, compiles that exact clean check,
hydrates those values into the new frame layout, runs only the new instruction suffix, and
commits a new logical snapshot only when the entry returns. A later non-escaping closure can
therefore turn an older local into a shared cell without changing or replaying its value, and
a panic cannot leak assignments through that cell. `Task` and `Channel` values keep their
language-level identity across entries; effects already performed through an identity (like
printed output) are observable effects, not state the prompt pretends to roll back. Saving
`:source` removes the incremental boundary, and that file remains an ordinary
program for the comparison of the two engines. A persisted closure names its source owner and ordinal, not
an arena expression index or dense bytecode body index: appending a declaration may renumber
both compiler representations without changing which closure value the session already holds.
A persisted named function uses the same stable module-and-source-item identity. Dense `FnId`s
remain an internal property of each checked batch and are resolved only when the value is called;
in particular, inserting a declaration before generated `main` cannot retarget an older `main`
value to that declaration.

## Build, authority and package commands

| Command | Does |
| --- | --- |
| `wzi build` | A standalone native executable ([ADR-0230](../decisions/0230-native-code-is-built-ahead-of-time-and-runs-only-what-it-compiled.md)), with the launch `--allow`, `--deny-all` and `--max-call-depth` give it as for `wzi run`. A program the object backend cannot compile is refused, naming the first failing body and instruction. On x86-64 Linux, the release archive puts `wzi` in `bin/` and its linker and runtime archive in `lib/wizzy/`. Keep those directories together. From a checkout, `python3 scripts/toolchain.py <root>` stages that same layout. `--emit image` writes the portable bytecode image of the closed v1 subset instead. |
| `wzi build --emit wasm --output app.wasm` | A [core WebAssembly module](../../crates/wizwasm/) for the same scalar subset as `--emit image`. Its only possible imports are the `TargetDriver` console writers. The host calls `main` and reads its exit status. The [OS compatibility run](../os-userland.md) is separate. |
| `wzi capabilities` | Derived authority manifest ([authority.md](authority.md)); a function that reaches a component prints `component-enforced (component formatter.open)` ([chapter 15](../spec/15-foreign-boundaries.md#instantiating-a-component)), and one that reaches a binding prints `trusted-native (binding zstd.compress)`. `wzi doc` prints the same class beside every function that reaches foreign code. |
| `wzi authority-transition` | Compare one function's authority before a candidate edit; see [comparison limits](#comparing-authority-before-an-edit). |
| `wzi interface`, `wzi interface-diff`, `wzi diff-certificate`, `wzi def-hash` | The [interface queries](#interface-queries). |
| `wzi add <pkg>` | Require a dependency in `wzi.toml` and pin the resolved build in `wzi.lock` ([chapter 14](../spec/14-packages.md)), after showing the six-fact diff and applying the root `[policy]`. |
| `wzi update [pkg]` | Resolve again and rewrite `wzi.lock`, showing the same diff; with a name, raise that dependency's minimum. `--non-interactive` never prompts. |
| `wzi publish --registry <dir> [--key <file>] [--registry-key <file>]` | Publish the package to a directory registry: artifact first, index last. `--key` signs the release with the publisher's Ed25519 seed; `--registry-key` signs a new owner list. |
| `wzi yank <pkg> <version> --registry <dir>` | Stop new resolutions from choosing a version; a locked one still builds. |
| `wzi audit` | The six facts of every locked package under the root `[policy]`, the yanked versions and the program identity; exits 1 on an unacknowledged `deny`. `--json` serves the same query; `--acknowledge <package@version> <fact> <digest>` records a reviewed change. |
| `wzi explain-memory [path]` | Show uniqueness/reuse/allocation decisions ([memory.md](memory.md)), or `--json` for the same as data. It reports what the engine decides today: which places are ownership-threaded rather than copied and which `inout` places share their value with the call, how many hops of a path each write uniquifies, which slices keep their source's storage alive, and how each channel send and spawned capture crosses to another task. |

A command that loads a project reads `wzi.toml` and `wzi.lock` first and refuses before it launches
anything when they disagree, with `lockfile-stale`, `artifact-mismatch` or `not-cached`. `--offline` is
accepted by every command that loads a project and by `add`, `update` and `audit`, and never reaches a
registry. `wzi capabilities --json` carries a
`dependencies` section for a package project with the program identity
([chapter 14](../spec/14-packages.md#program-identity)), and `wzi audit --json` prints it beside the
facts. The install diff is one query over the lock and the graph after the change
([chapter 14](../spec/14-packages.md#the-install-diff)): `wzi add`, `wzi update` and `wzi audit` render and
record it, and a `deny` the lock holds no acknowledgment for exits 1 with the exact commands that accept it.

`wzi build` publishes only a new destination through the shared output transaction. Its
random create-new stage is synchronized before a no-clobber link, cleanup verifies the
stage's physical identity, and supported directory metadata is synchronized after install
and cleanup. An existing file, link, or directory and a concurrent newcomer are never replaced.

## Simulated schedule tests

`wzi test --schedules N` admits the selected test blocks under the command's authority
grant, then runs each against a simulated host. Each seed beginning with `--seed` runs
a FIFO baseline to establish its horizon, then one depth-three PCT sample. After the
horizon, FIFO continues the run so an indefinitely yielding task cannot prevent a runnable
canceller from making progress. Ordinary seeded simulation uses a 10,001-choice horizon
followed by the same FIFO continuation.
Each PCT run replays its recorded decisions and effects. Assertions, runtime failures
and replay divergence fail the command. Human output names the strategy and seed for
each run; JSON results give both as fields. `--simulation FILE` supplies the same JSON
world as the fault matrix. Coverage and the fault matrix each have their own run and
report, so they do not combine with `--schedules`.

## Planned testing features

In planned order: capability-value mocking (fake `time`/`random`/`net`, the
tail-resumptive capability values of [effects.md](effects.md)), snapshot testing,
property testing and fuzzing.

## Design rules for all tooling

1. Every command that renders an *answer* as human text has a `--json` twin, and
   `wzi query` prints the answer as JSON directly. Diagnostics also emit `--format sarif` for
   CI/code-scanning interop. The twin is the *query's* answer rather than a second
   rendering of it, so the two cannot drift. Three commands are outside the rule because their output is not the
   compiler's: `wzi run` prints what the *program* prints, `wzi repl` is a session rather
   than a command, and `wzi merge` writes a file and answers with its exit status.

   **A failure is an answer too.** A command that cannot do the job at all, such as an unreadable
   file or a directory with no sources, answers in the format it was asked for: an
   `{"error": {"code", "message"}}` object under `--json`, and under `--format sarif` a
   log whose invocation is `executionSuccessful: false` with a tool-execution notification.
   Prose on stderr is what `--json` exists to avoid, and a caller that has to parse English
   to learn why a run failed has no JSON twin at all.

   **So are the diagnostics of a program that does not check.** A command that refuses to
   run because the program is broken still answers under `--json`, with the diagnostics as
   data, not the rendered text, and not the rendered text *followed by* the JSON, which
   parses as neither.

   **Which stream: the product goes to stdout.** For `wzi check` the product *is* the
   diagnostics, so they go there. Every other command produces something else, a page or an
   effect tree or a memory report, and writes its diagnostics to stderr, so that
   `wzi doc > page.html` yields a page rather than a page with errors in it.

   **A reader that stops reading ends the command quietly.** When stdout or stderr is a pipe
   whose reader has gone (`wzi doc | head`), the command stops at that write and exits with
   status 141, what a shell reports for a process a closed pipe ended, with no message. Any
   other failure to write is an error with status 1. A program run by `wzi run`, `wizrun` or its
   own executable that writes to such a pipe sees the write fail as its own error, so its cleanup runs, and
   then the run ends the same way ([host-semantics.md](host-semantics.md)).

   **Positions count from zero in JSON and from one everywhere else.** `--json` reports
   `line` and `column` the way the LSP does, because its first consumer is an editor and
   converting twice is how a caret ends up one character off. Human text and SARIF both
   count from one, because that is what each of those readers expects. `span` is always a
   byte offset into the file, and is the number to use when the other two disagree.

   **`--format` has no default.** `--json` names the data twin and `--format` names an
   emitter, so a caller may write either; when both are written, `--format` wins, so
   `--json --format human` gives human text.
2. Anything exposed to a tool comes from the compiler query database; no frontend owns
   separate language knowledge. The CLI, JSON query service, LSP server, and MCP server are
   thin clients of that engine ([compiler-architecture.md](compiler-architecture.md)).
   The service catalogue and MCP tools literally share one dispatch table, and the MCP
   tool list is generated from it. The service, `wzi fix`'s settling algorithm
   (`Session::fix_all_with_request`) and the validation of rename edits are compiler
   library code; the frontends convert and transport the answers. LSP maps the editor operations its protocol advertises
   into the same engine; it does not expose every catalogue-only question. Mapped
   operations share compiler answers rather than parallel semantic implementations.
   Their stdio transports share one byte-bounded reader: JSON messages are capped at
   64 MiB, and LSP also caps a header line at 8 KiB and a header block at 64 KiB.
   A refused frame is drained before the next one is read, so malformed input cannot either
   allocate without bound or desynchronize the session
   ([ADR-0099](../decisions/0099-compiler-protocol-input-is-bounded.md)).
   LSP admits at most 64 queued frames and 64 MiB of aggregate queued message bodies.
   Valid cancellation notifications bypass that capacity so they can still stop admitted
   work; overload drains the admitted queue, emits one `-32000` error, and closes with a
   failing exit status, as does a framing failure that loses the message boundary after
   its `-32700` error. The queue lock protects only queue state, never parsing, input, cancellation, or compiler
   work
   ([ADR-0154](../decisions/0154-persistent-frontends-bound-state-before-publication.md)).
   The LSP boundary also validates JSON-RPC lifecycle and positions before dispatch (a
   character past a line end means the line end, and only a missing line or a split
   surrogate pair is refused), retains each client's exact document URI spelling
   separately from compiler path identity, publishes document versions, and chooses `changes`, `documentChanges`, and
   file operations only from advertised client capabilities. Extensible capability enums
   accept well-formed vendor values while selecting only representations the server emits
   ([ADR-0109](../decisions/0109-editor-protocol-state-is-lossless-and-negotiated.md)).
   File URI authorities are local: empty and `localhost` are accepted, while remote
   authorities and Windows network/device path aliases are refused before source loading
   ([ADR-0154](../decisions/0154-persistent-frontends-bound-state-before-publication.md)).
   The MCP boundary serves both eras: legacy clients negotiate initialization state, while
   modern requests carry version and capabilities each time and pass an explicit bounded
   workspace handle to program-dependent tools. Its JSON Schema, the plain service banner,
   runtime parameter validation, and closed query dispatcher all consume the same typed
   catalogue; protocol-shape failures remain JSON-RPC errors and known-tool failures remain
   tool results
   ([ADR-0110](../decisions/0110-tool-protocol-state-and-query-schemas-are-one-contract.md),
   [ADR-0113](../decisions/0113-mcp-eras-and-application-state-are-explicit.md)).
   A legacy result's `structuredContent` is always an object, because the 2025-06-18 and
   2025-11-25 schemas declare it one; the earlier negotiated versions do not declare the
   field, and their open result type lets it pass. An answer that is not an object arrives
   as `{"result": ...}` with the same JSON as its text twin. The modern schema admits any
   JSON value and carries the answer as it is.
3. Tools never guess: they read WIR-H facts. If a tool wants information the IR lost,
   the fix is to stop erasing it, not to re-derive it heuristically.
4. `wzi fix` applies only `MachineApplicable` suggestions automatically; a **semantic
   merge driver for `uses` clauses** ships with the toolchain so machine-maintained
   effect lines never cause manual merge conflicts (`wzi merge`; install it
   with `git config merge.wzi.driver "wzi merge %O %A %B %A"` and
   `*.wzi merge=wzi` in `.gitattributes`; it resolves a conflict **only** when the base and
   sides name the same functions and the sides differ nowhere but their clauses. Its
   three-way set merge preserves a removal made by either side and combines additions.
   Divergent public additions remain a conflict unless one side already approved the
   complete superset, because public excess is legal compatibility headroom rather than a
   `dead-effect` error
   ([ADR-0103](../decisions/0103-uses-merge-is-base-aware.md))). A CI check that treats
   effect-*added* as a human-ack change (like a lockfile) and effect-*removed* as auto-clean
   is designed, and no workflow runs it yet.
   Both the semantic result and Git's ordinary three-way fallback render in memory before the
   shared output transaction publishes them. When the destination is `%A` or a physical alias,
   publication requires the exact bytes the driver analyzed; Git never truncates the worktree
   path in place, and a stale, linked, non-regular, read-only, or busy target is retained.

   Canonical-name migration is compiler-owned semantic rename, not a collection of text
   fix-its. `wzi fix` computes every cross-file edit and module filename change in memory,
   runs syntax and semantic fixes to a fixed point, formats parseable outputs, and rechecks
   before staging any file: a fixed root module that shows an error the original did not
   show on the same token refuses the whole commit (`fix-left-an-error`), and a name another
   package declares is reported for that package, not renamed. A name the program's errors
   leave with no meaning could be a use the rename misses or a clash with the new name, so
   `wzi fix` leaves out a rename from or to it and an explicit rename is refused
   (`not-renamable`). It verifies the backed-up originals still match the analyzed
   revisions, then installs every staged output or restores every original. `--check`
   executes the identical virtual transaction without touching the filesystem.

## Editor integrations

The Visual Studio Code extension in [editors/vscode](../../editors/vscode/README.md) is
a thin client: syntax highlighting plus `wzi lsp`, with no bundled compiler. It resolves
an explicit `wizzy.server.path` before `wzi` on `PATH` and starts the server only in
trusted workspaces; highlighting works in any workspace. Its TextMate grammar is the one
the site highlights code blocks with, so the two cannot drift apart.

Visual Studio Code is the one reference integration until the public preview; other
editors connect a generic Language Server Protocol client as explained in
[editor setup](../../site/src/content/docs/guides/editor-setup.md).
The server resolves find references through the compiler's semantic occurrence graph
across a loaded project ([ADR-0257](../decisions/0257-project-references-use-resolved-occurrences.md)).
The request can include declarations; a loose file cannot supply project-wide reverse uses.
[STATUS.md](../../STATUS.md) owns release and implementation status.

## Distribution

This section covers how the toolchain reaches someone who has not cloned the repository.
Until the [releases page](https://github.com/wizards-ecosystem/wizards-ink/releases) lists a
release, the commands above run only from a clone.

crates.io is a *source* registry rather than a binary one: publishing to it publishes the
compiler itself, permanently and publicly, because compiling on the user's machine is how it
distributes. The table below says where to see what each channel has published.

crates.io has one global namespace, first-come and permanent, and claiming a name requires
publishing something, which is why the names were claimed before any release. The eleven names the release publishes were claimed as `0.0.0`
placeholders: `wzi` and `wizc` on 2026-08-29, `wizrt` and `wizrun` on 2026-09-06, and `wizir`,
`wizexec`, `wizcomp`, `wizgen`, `wizvm`, `wizwasm` and `wizhost` on 2026-12-22. A placeholder carries no
implementation. Trusted Publishing below needs a hand-published first version of every crate
regardless, so these eleven publications are that bootstrap and not a separate errand.

| Channel | State |
| --- | --- |
| GitHub Releases | Archives of the compiler written in Wizzy for x86-64 Linux, gnu and musl ([ADR-0244](../decisions/0244-the-first-preview-offers-x86-64-linux-only.md)), built on `v*` tags by `.github/workflows/release.yml`. The [releases page](https://github.com/wizards-ecosystem/wizards-ink/releases) lists what a tag has published. |
| crates.io | `cargo install wzi --locked` builds the Rust compiler and its CLI. For standalone executables, [install the linker and runtime with the compiler](../../site/src/content/docs/learn/installation.md#build-from-source) or use a release archive. The release job publishes eleven crates, including the standalone `wizrun` runner, compiler libraries and runtime, in the order below. **Gated on the first release**: a `0.0.0` version is a placeholder, and [the crate page](https://crates.io/crates/wzi) shows the current version. |
| Script installer | Deferred. It is not worth owning before the first tagged release proves the archives are right. |
| System package managers | Post-preview (G-118): project-maintained Homebrew tap, WinGet and Scoop manifests, and a Nix package consume the exact GitHub Release archive and SHA-256. They are distribution channels, not alternate builds or binary sources. |

**Release versions follow the program map.** The
[program map](../../ROADMAP.md#program-map) names each gate with a version.
The workspace version is `0.5.0` for the first public preview. A source version
identifies that build. The milestone declarations establish which gates and
language levels are held. A published version can never be renumbered or
withdrawn, so crates are published only after their gate is held.

The [release workflow](../../.github/workflows/release.yml) publishes `wizrt`, `wizir`,
`wizexec`, `wizcomp`, `wizgen`, `wizvm`, `wizwasm`, `wizhost`, `wizc`, `wizrun`, then `wzi`.
It runs `cargo package -p wzi --locked` immediately before the last publish.

The registry resolves path dependencies by their versions, which are written literally in
the workspace dependency table because Cargo cannot inherit the workspace version into a
dependency requirement. A version bump therefore touches the workspace version and every
literal inter-crate requirement together.

**Publishing is tokenless.** crates.io Trusted Publishing exchanges GitHub's OIDC identity
for a registry token that expires in minutes and is revoked when the job ends, so no
long-lived credential is stored in this repository. It cannot bootstrap itself: the first
version of each crate is published by hand, and the trust relationship is configured on
crates.io afterwards, naming this repository and `release.yml`. The job runs in a `release`
environment whose required-reviewer rule puts a person in front of an irreversible action,
and it refuses to run at all if the tag does not name the version in the manifest.

A tag whose version has a prerelease component (`v0.1.0-rc.1`) publishes as a
prerelease; a hyphen in build metadata alone does not. A manual
`workflow_dispatch` run retains the build rehearsal as a workflow artifact and creates no
GitHub Release, crates.io publication, or public attestation. The artifact has the
repository's access controls. This exercises the build without spending a version.

On a public tag, the `assemble` job retains the matched `release-bundle-v<version>` for
seven days. The `crates-io` job waits for the existing `release` environment review, rechecks
that bundle and the tag, then attests the archives, publishes the GitHub Release and publishes
the crates. Only after that job succeeds can `approve-site` attest and retain the site archive in the
`production` environment. That step does not deploy the site. Every
release run in a private repository fails in its first job; a manual rehearsal never tests
registry publication.

The [agent rehearsal](../../evals/agents/README.md) tests the exact candidate source commit
C. Its complete prompts, transcripts, project snapshots, graders, original archive manifests
and independent review remain privately retained
([ADR-0266](../decisions/0266-private-studies-publish-a-validated-summary.md)). A fresh private
validation exports the canonical public summary in E, whose sole parent is C and sole tree
addition is that summary. The verified signed tag at C contains exactly one
`Wizzy-Agent-Evidence: E` line, with E's full SHA. C's trusted scripts and cases validate the
summary, complete matrix and release binding before public attestations or publication.
Hashes bind the privately reviewed material; execution, session freshness and reviewer
independence remain signer judgments. The signer reruns the private export and compares its
exact bytes with E before signing.

Manual runs may supply E through `evidence_commit`; omitting it explicitly leaves the agent
gate unverified while allowing the build rehearsal. Its `release-rehearsal-v<version>` bundle
contains native/skill archives, checksums and separate workflow provenance. Rehearsals use
those exact archives. Every rebuilt archive must match E's expected digest, and the entire
archive set must match before the protected publication job makes any public attestation.

Archives normalize order, ownership, permissions and timestamps. Native binary
reproducibility still has to hold across candidate and release builds: a changed archive
blocks promotion and requires a corrected candidate process. Neither archive metadata
normalization nor the existing-release comparison permits replacing the rehearsed bytes.

`.github/workflows/ci.yml` checks x86-64 Linux, the one host a release offers, before anything is
built. `.github/workflows/platforms.yml` runs the workspace tests, the standalone package and the
runtime benchmarks on Windows and macOS on request, so a platform difference there blocks G-139 and
not a release.

The compiler also type-checks for `wasm32-unknown-unknown` with its native backend `cfg`'d
out, which is what a browser playground would need, and CI runs `cargo clippy` on that target,
which generates no code. The playground itself is not built.
