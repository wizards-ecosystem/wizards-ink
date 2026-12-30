# Starter tasks

Each card below is one bounded change an outside contributor can make without knowing the
project's history: it names the files to read and change, the check that shows it works,
when it is done, and what it leaves alone. The cards are grouped by contribution lane, the
area of the code a change touches, and none depends on another card or on the roadmap rows
the core team is working.

To take one, open a [task claim](https://github.com/wizards-ecosystem/wizards-ink/issues/new?template=task.yml)
naming the card, then follow [CONTRIBUTING.md](../../CONTRIBUTING.md), including its policy
for AI-assisted work. Any answer to a claim comes in its issue, and the integrator reviews and
merges pull requests ([GOVERNANCE.md](../../GOVERNANCE.md#delegation)). You need not wait for an
answer to start; if a claim or a pull request
stays quiet, comment on it.

Run every command from the checkout root in a POSIX shell. A corpus program is checked by the
corpus runner, which `WIZZY_CASES` narrows to the programs whose path contains its value;
`WIZZY_BLESS=1` writes a program's expected output files, which you then read and commit
([CONTRIBUTING.md](../../CONTRIBUTING.md#checks-run-in-tiers) describes the corpus). Small
means a few hours for someone new to the code; medium means a day or two.

If the code disagrees with a card, for example the checker accepts what the card says it
refuses, stop and report it in the claim: that is a finding, and the card is wrong, not the
code you were about to annotate.

## Fuzzing

### fuzzing-1: Seed the parser and checker targets with the M1 forms

**Goal.** Give the `parser` and `checker` fuzz targets seeds that use the six forms added at
M1, which no tracked seed uses today: `if let` and `while let`, ordering chains, optional
import aliases, two-phase `inout`, labeled payloads and struct updates (`Type(..base, field: value)`).

**Read.** [fuzz/README.md](../../fuzz/README.md), `fuzz/src/lib.rs` (`check_tree`,
`check_program`), `fuzz/src/seed_tests.rs`, the six forms in
[ADR-0136](../decisions/0136-six-ergonomic-changes-close-the-syntax-faucet.md) and the spec
chapters it names, and an existing seed such as `fuzz/corpus/checker/inout-alias.wzi`.

**Change.** New `.wzi` files under `fuzz/corpus/parser/` and `fuzz/corpus/checker/`, and the
seed counts and byte totals in `fuzz/README.md`.

**Check.**

```sh
cargo test --locked -p wizards-ink-fuzz --lib
```

**Done when.** Each of the six forms appears in at least one parser seed and one checker seed;
every checker seed parses with no syntax diagnostic, since `check_program` skips such inputs
and the seed would test nothing; the seed test passes; and the README's seed table matches
the files. A checker seed's first byte also picks its work budget, so say in the pull request
which budget each new seed gets.

**Out of scope.** Running an AFL campaign, new targets, regressions, and `fuzz/src/lib.rs`.

**Size.** Small.

## Transactions

### transactions-1: Pin that a field probe and a function probe leave nothing in each other

**Goal.** Add one `check-fail` corpus program showing that the checker tries a dot call's
callable-field reading and its function reading independently, as
[ADR-0049](../decisions/0049-callable-fields.md) requires: when exactly one fits it is the
call and nothing is reported, and when both fit the call is `ambiguous-call`. No corpus
program covers the field-and-function case today.

**Read.** ADR-0049, [ADR-0070](../decisions/0070-dot-call-viability-is-input-local.md), the
uniform call syntax section of [spec chapter 5](../spec/05-functions.md),
`crates/wizc/src/check/infer/walk/method_choice.rs`,
`crates/wizc/src/check/infer/walk/probes.rs` (`probe` opens a transaction and rolls it
back), `crates/wizc/src/check/infer/transactions.rs`, and the program format in
`crates/wizc/tests/programs/refusals/a_dot_call_names_one_function.wzi`.

**Change.** One new file,
`crates/wizc/tests/programs/refusals/a_callable_field_and_a_function_of_its_name_are_ambiguous.wzi`.
Use separate struct types so the functions do not overlap (two functions whose first
parameters overlap are `duplicate-name`): one whose field fits a call that its function
refuses, one whose function fits a call that its field refuses, one where both fit, and the
same through `?.` on an optional receiver.

**Check.**

```sh
WIZZY_CASES=a_callable_field_and_a_function_of_its_name cargo test --locked -p wizc --test corpus every_program_behaves_as_recorded
```

**Done when.** The program passes; each line where one reading fits carries no annotation and
reports nothing; each line where both fit carries `//~ ERROR ambiguous-call`.

**Out of scope.** Changing the checker or the diagnostic's text.

**Size.** Small.

## Runtime trusted base

### runtime-1: Make the corpus read the deferred-drop drain counters

**Goal.** The runtime retires abandoned values on a deferred queue at most
`DEFERRED_DROP_BUDGET` values a turn, teardown included
([ADR-0140](../decisions/0140-teardown-retires-through-bounded-synthetic-turns.md)), and it
counts every drain. The heap test checks a single reclamation path. Make every VM run in
the corpus assert the bound, including turns that run after the program exits.

**Read.** ADR-0140; `RuntimeCounters` and `record_deferred_drained` in
`crates/wizexec/src/interp/heap.rs`; `drain_values` and `drain_deferred` in
`crates/wizexec/src/interp/value.rs`; `DEFERRED_DROP_BUDGET` and the teardown task in
`crates/wizvm/src/lib.rs`; `run_on` and `Counted` in `crates/wizc/tests/corpus.rs`; and
`measured` in `crates/wizc/tests/corpus/peaks.rs`.

**Change.** `crates/wizc/tests/corpus.rs`; `crates/wizvm/src/lib.rs` only to make the budget
nameable from the test. If no corpus program drains in more than one turn, also one new
`run` program under `crates/wizc/tests/programs/core/` that abandons more values than one
turn takes, so the assertion is not vacuous.

**Check.**

```sh
WIZZY_CASES=a_scope_retires_results_between_its_owners cargo test --locked -p wizc --test corpus every_program_behaves_as_recorded
```

Use the new multi-turn program's name instead if you add one. Then, once and locally,
lower the asserted bound below the largest batch that program reaches, see the runner
fail naming it, and restore the bound. At batch landing, the integrator runs the same
command without `WIZZY_CASES` over the whole corpus.

**Done when.** Every run on the VM engines fails if `max_deferred_batch` exceeds the budget;
at least one program records more than one deferred turn; the check passes; and the pull
request quotes the negative control's failure.

**Out of scope.** The native tier's drains, `STATUS.md` (the maintainer updates its wording),
and changing the budget.

**Size.** Medium.

## Formal arguments

### formal-1: Cite the program that refuses a `break` escaping a frame in T1's matrix

**Goal.** The matrix of T1, type soundness, in [the argued cases](../formal/arguments.md#t1-type-soundness)
says a `break` or `continue` escaping a call frame is "refused statically; no program
reaches step 5" and names no program. Make one corpus program show that refusal for the case
`[R-CALL]` step 5 describes, a closure written inside a loop, and cite it in the row.

**Read.** The T1 section of `docs/formal/arguments.md` (Progress, the call frame case),
`[R-CALL]` in [Wizzy Core](../formal/core.md),
`crates/wizc/tests/programs/refusals/break_and_continue_stay_inside_a_loop.wzi`, the
`outside-loop` check in `crates/wizc/src/check/infer/walk/expressions.rs`, and the
per-body `loop_depth` in `crates/wizc/src/check/infer/bindings.rs`.

**Change.** Extend `break_and_continue_stay_inside_a_loop.wzi` with a closure written inside a
`for` body whose own body says `break` and `continue`, each annotated
`//~ ERROR outside-loop`; edit that one row of the T1 matrix in `docs/formal/arguments.md` to
name the program.

**Check.**

```sh
WIZZY_CASES=break_and_continue_stay_inside_a_loop cargo test --locked -p wizc --test corpus every_program_behaves_as_recorded
```

**Done when.** The program passes with the new refusals, and the row names it without changing
the row's evidence class.

**Out of scope.** The argument's text and every other matrix row.

**Size.** Small.

## Package security

### packages-1: Pin the refusal of a dependency that names another package

**Goal.** A path dependency whose own `wzi.toml` names a different package is refused with
`package-identity-mismatch` (`read_member` in `crates/wizc/src/package/resolution.rs`), which
stops one package standing in for another. No test reaches that refusal. Add a corpus project
that does.

**Read.** [Spec chapter 14](../spec/14-packages.md), `read_member` and `path_member` in
`crates/wizc/src/package/resolution.rs`, the project rules at the top of
`crates/wizc/tests/corpus.rs`, and the template
`crates/wizc/tests/programs/manifests/dependency_root_table/`, whose dependency is refused
the same way.

**Change.** One new directory,
`crates/wizc/tests/programs/manifests/dependency_names_another_package/`: a copy of
`dependency_root_table/` whose `vendor/d/wzi.toml` names a package other than `d` and has no
`[policy]` table, with `main.stderr` and `main.exit` written by `WIZZY_BLESS=1`.

**Check.**

```sh
WIZZY_CASES=dependency_names_another_package cargo test --locked -p wizc --test corpus every_program_behaves_as_recorded
```

**Done when.** `main.stderr` starts `package-identity-mismatch:` and names both the asked-for
and the declared package, `main.exit` is `1`, and the check passes without `WIZZY_BLESS`. If
another refusal comes first, change the project until this one is the one reported.

**Out of scope.** Registry packages, `registry-key-mismatch`, and changing the resolver.

**Size.** Small.

## Drivers

### drivers-1: Settle whether `wzi reduce` leaves a timed-out test's descendants running on Windows

**Goal.** The Windows driver puts a child in a job object. The process tests exercise panic
and cancellation. Check the [reducer's timeout](../../STATUS.md#native-libraries-and-simulation)
through the command line on Windows, and fix the driver if a descendant survives.

**Read.** `Test::run` and `Test::execute` in `crates/wzi/src/reduce.rs`;
`kill_on_close_job`, `finish` and `terminate_job` in
`crates/wizexec/src/runtime/host/windows.rs`; the process-group path in
`crates/wizexec/src/runtime/host/unix.rs`; and `a_panic_ends_the_child_and_its_descendants`
with its `tree` child mode in `crates/wizc/tests/host_process.rs`.

**Change.** Nothing if the descendants end. Otherwise
`crates/wizexec/src/runtime/host/windows.rs`.

**Check.** On Windows with the `x86_64-pc-windows-gnu` host:

```sh
cargo test --locked -p wizc --test host_process
```

Then run `wzi reduce` with `--timeout 1` on any program, with a test command that starts a
grandchild that sleeps for a minute, writes the grandchild's process id to an absolute path
outside the reducer's scratch directory and then sleeps itself. After `wzi reduce` returns,
confirm it reported a timeout and look up the recorded id with `tasklist /FI "PID eq <id>"`.

**Done when.** The claim issue or pull request records the commands and their output on a
named Windows version; if a descendant survived, the fix is in, `host_process` passes on
Windows, and it still passes on Linux.

**Out of scope.** `STATUS.md` (the maintainer edits it from your result), the Unix path, and
the reducer's search.

**Size.** Small to find out, medium if a fix is needed. Needs a Windows machine.

## Native bindings

### bindings-1: Pin the binding header refusals no program names

**Goal.** The checker refuses a malformed `binding` declaration with four codes that no corpus
program or test names: `foreign-unknown-clause`, `foreign-duplicate-clause`,
`foreign-missing-clause` and `foreign-return-mismatch`. Add one `check-fail` program that
reaches each.

**Read.** The binding sections of [spec chapter 15](../spec/15-foreign-boundaries.md);
`binding` and `native_return` in `crates/wizc/src/foreign/contract.rs`; and the format of
`crates/wizc/tests/programs/refusals/a_binding_clause_names_what_its_wrappers_reach.wzi`.

**Change.** One new file,
`crates/wizc/tests/programs/refusals/a_binding_header_names_each_clause_once.wzi`, with one
binding per mistake: a clause the header does not take, a clause written twice, a header
missing one of `abi`, `trust`, `affinity`, `twin` and `error`, and a member whose `returns`
clause does not match its return type.

**Check.**

```sh
WIZZY_CASES=a_binding_header_names_each_clause_once cargo test --locked -p wizc --test corpus every_program_behaves_as_recorded
```

**Done when.** The program passes and each of the four codes is annotated on the line the
checker reports it. A `check-fail` program is never run, so no native library is built or
loaded.

**Out of scope.** Diagnostic text, `crates/wizc/tests/native_binding.rs`, and the native
loader.

**Size.** Small.

## Components

### components-1: Pin the component declaration refusals

**Goal.** A `component` declaration names its WIT world once, as `world "package:namespace/world"`,
and the primitives its wrappers call cannot be written by hand
([spec chapter 15](../spec/15-foreign-boundaries.md#component-clauses)). No corpus program
reaches `component-world-form` or `component-primitive`. Add one `check-fail` program that
does, as `a_program_does_not_call_the_native_primitive.wzi` does for bindings.

**Read.** The component sections of spec chapter 15; `component` in
`crates/wizc/src/foreign/contract.rs`; `refuse_builtin_use` in
`crates/wizc/src/check/infer/walk/calls.rs`; the `component_call` entry in
`crates/wizir/src/language.toml`; and
`crates/wizc/tests/programs/refusals/a_program_does_not_call_the_native_primitive.wzi` and
`crates/wizc/tests/programs/core/a_component_with_no_lock_is_refused_at_instantiate.wzi`.

**Change.** One new file,
`crates/wizc/tests/programs/refusals/a_component_declaration_names_one_world.wzi`: a world
that is not a string, a world string not of the form `package:namespace/world`, a world
written twice, and a hand-written call of a component primitive.

**Check.**

```sh
WIZZY_CASES=a_component_declaration_names_one_world cargo test --locked -p wizc --test corpus every_program_behaves_as_recorded
```

**Done when.** The program passes, annotating `component-world-form`,
`foreign-duplicate-clause` and `component-primitive` where the checker reports them.

**Out of scope.** The runtime in `crates/wizcomp`, which a `check-fail` program never reaches,
and Wasm artifacts.

**Size.** Small.

## Algorithms

### algorithms-1: Add LeetCode 846, Hand of Straights, to the comparison suite

**Goal.** The [comparison suite](../../evals/leetcode/README.md) holds 130 problems solved in
Wizzy, Python, Go and Rust. LeetCode 846 is one of the catalogue problems the last
qualification left unwritten. Add it in all four languages.

**Read.** `evals/leetcode/README.md`, `evals/leetcode/suite.json`, a solved problem of the
same family such as `evals/leetcode/problems/lc0045_jump_game_ii.wzi` with its drivers in
`evals/leetcode/comparisons/numeric-sequences/lc0045_jump_game_ii/`, and the suite loop in
`crates/wizc/tests/corpus.rs` that checks each problem and runs each Wizzy driver.

**Change.** `evals/leetcode/problems/lc0846_hand_of_straights.wzi` with `test` blocks;
`evals/leetcode/comparisons/numeric-sequences/lc0846_hand_of_straights/main.{wzi,py,go,rs}`;
one entry in `evals/leetcode/suite.json`; and the count in `evals/leetcode/README.md`.

**Check.**

```sh
WIZZY_CASES=lc0846 cargo test --locked -p wizc --test corpus every_program_behaves_as_recorded
cargo build --locked --release -p wzi
python3 evals/leetcode/compare.py --wzi target/release/wzi --filter 846 --runs 1
```

**Done when.** Both checks pass and the four drivers print the pinned output for the pinned
input.

**Out of scope.** Other catalogue problems, timings as a claim, and `compare.py`.

**Size.** Small.

## Docs

### docs-1: Explain the four resource codes `wzi explain` cannot answer

**Goal.** `wzi explain <code>`, and the editor's **Wizzy: Explain Diagnostic**, print a
long-form explanation from `crates/wizc/src/standard/explanations.md`. Four codes the
checker reports about resources have none: `resource-borrow-conflict`,
`resource-overwritten`, `resource-moved-in-loop` and `resource-field`. Write them.

**Read.** [docs/writing.md](../writing.md), [spec chapter 12](../spec/12-resources.md), the
existing entries `resource-not-consumed` and `resource-captured` in `explanations.md`, and
the programs that refuse each code:
`crates/wizc/tests/programs/laws/a_read_loan_and_an_inout_never_share_a_place.wzi`,
`crates/wizc/tests/programs/refusals/a_field_given_back_in_a_loop_is_overwritten_by_the_next_turn.wzi`,
`crates/wizc/tests/programs/refusals/a_resource_is_not_moved_in_a_loop.wzi` and
`crates/wizc/tests/programs/refusals/a_resource_field_is_not_moved_out_alone.wzi`.

**Change.** Four entries in `crates/wizc/src/standard/explanations.md`, each in the existing
shape: the code as a heading, one sentence saying what was refused, why the language refuses
it, a short example, and the fix.

**Check.**

```sh
cargo run --locked -p wzi -- explain resource-borrow-conflict
cargo run --locked -p wzi -- explain --list
```

Run the first for each code: it prints the entry and exits 0. The second loads the whole
catalogue, which refuses a malformed or duplicate entry.

**Done when.** All four codes print their entries, and each example is refused with its code
when checked with `wzi check`.

**Out of scope.** Other codes, diagnostic messages, and the site.

**Size.** Small.

## Editors

### editors-1: Highlight `binding` and `component` declarations as shipped syntax

**Goal.** In [the Visual Studio Code extension](../../editors/vscode/README.md)'s grammar,
`component` is scoped as a future reserved word and `binding` is not highlighted, yet both
head shipped declarations (`binding NAME from "lib" { ... }`,
`component NAME from "file.wasm" { ... }`). Highlight each as a keyword at the head of an
item, and nowhere else: elsewhere `binding` is an ordinary name and `component` stays
reserved ([spec chapter 15](../spec/15-foreign-boundaries.md#declarations)).

**Read.** `editors/vscode/syntaxes/wzi.tmLanguage.json` (the `keywords` and
`future-keywords` rules), `editors/vscode/highlighting.wzi`, `editors/vscode/README.md`, and
the parser's reading in `crates/wizc/src/syntax/parser/foreign.rs`.

**Change.** `editors/vscode/syntaxes/wzi.tmLanguage.json`, and `editors/vscode/highlighting.wzi`
gains one `binding` and one `component` declaration plus a local named `binding`.

**Check.** From `editors/vscode/`:

```sh
pnpm install --frozen-lockfile
pnpm check
pnpm package
code --install-extension wizzy.vsix
```

Open `highlighting.wzi` and run **Developer: Inspect Editor Tokens and Scopes** on each word.

**Done when.** At an item head both words carry a `keyword` scope; the local named `binding`
carries none; `component` elsewhere keeps its reserved scope; the pull request lists the
scopes observed. The site highlights code with the same grammar, so mention any page whose
highlighting changes.

**Out of scope.** A test harness for the extension, the language server, and other grammar
rules.

**Size.** Small.
