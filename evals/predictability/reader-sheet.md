# Reader sheet

You will read sixteen short Wizzy programs and predict what each one does. Wizzy is a new
programming language, so nobody expects you to know it; we are measuring whether its
rules are predictable to an experienced programmer, not testing you. Answer every
question, even when you are guessing, and say how sure you are.

The session has two phases for each group of snippets:

1. **Source only.** You have this sheet, the snippet files, and the one-page primer below.
   Write your answers, then hand the sheet in. You cannot change phase 1 answers later.
2. **Normal tools.** You get a fresh copy of the same questions and the tools listed under
   [Phase 2 tools](#phase-2-tools). Answer again. Changing an answer is fine; keeping one
   is fine.

Work alone. Do not discuss the snippets with anyone, including other readers, until the
facilitator tells you the study is closed.

## How to answer

For every question, fill in three fields:

| Field | What to write |
| --- | --- |
| Answer | Your prediction. For output questions, write the exact lines, in order. |
| Confidence | One number from the scale below. |
| Reasoning | One to three sentences: the rule you applied, or what you would have to know. |

In phase 2, also fill in:

| Field | What to write |
| --- | --- |
| Changed | Yes or no. |
| Tools used | Which tools you used for this question, and what they showed you. |

### Confidence scale

| Score | Meaning |
| --- | --- |
| 1 | A guess. Another answer is as likely as mine. |
| 2 | Leaning. I would want to check before relying on it. |
| 3 | Probably right. I would rely on it for code I was going to test anyway. |
| 4 | Confident. I would approve a code review that depends on it. |
| 5 | Certain. I would ship it without a test that checks it. |

## Primer

This is all the language you get in phase 1. It names constructs; it deliberately does not
explain the rules the questions ask about.

- `let x = e` binds an immutable name; `var x = e` binds a mutable one. Bare `x = e`
  assigns an existing `var`.
- `fn name(p: Type) -> Result uses io { ... }` declares a function. The last expression is
  its value. `uses io` is its effect clause; `io` is the authority to print.
- `a.f(b)` and `f(a, b)` both call a function `f`. There are no methods or classes.
- `struct` declares a record type. `enum` declares a tagged union. `T?` is `Option<T>`,
  with `Some(v)` and `None`. `Result<T, E>` has `Ok(v)` and `Err(e)`.
- `try e` unwraps an `Ok` or returns the `Err` from the enclosing function.
- `p: inout T` declares a parameter the callee can change; the caller writes `f(&x)`.
- `resource` declares a type with exactly one `close` function in its module.
- `scope { ... }` is a block that can start tasks. `spawn e` starts `e` on a new task and
  gives back a `Task<T>`; `t.join()` gives the task's value.
- `channel(n)` makes a `Channel<T>` with room for `n` messages. `send`, `receive` (which
  gives `Some(v)` or `None`) and `close` are its operations.
- `"text {expr}"` interpolates. `print(s)` writes a line to standard output.
- `panic(message)` and a failed `assert` stop the program with a message on standard
  error and exit status 1.

## Phase 2 tools

Normal tools are what a programmer has when working in the language for real:

- The `wzi` command line: `wzi run`, `wzi check`, `wzi effects` (with `--json`),
  `wzi explain-memory`, `wzi explain <code>`, and `wzi run --observations <dir>`.
- An editor connected to `wzi lsp`, with hover, go to definition, and diagnostics.
- The Wizzy documentation website and the language specification.
- Editing a copy of a snippet and running it.

Not allowed in either phase: other people, AI assistants, web searches beyond the Wizzy
documentation, and the Wizzy source repository, its tests, or its history.

## Questions

Every snippet starts with the same question:

- **Q0.** Write the complete standard output, in order, and the exit status. If the
  program stops with a panic, also write the first line of standard error.

### S01 (`s01_roster.wzi`)

- **Q1.** Line 22 binds `snapshot`. Do the changes on lines 24 to 27 show up in
  `snapshot`?
- **Q2.** Line 23 binds `first`. Does the push on line 24 change `home`?
- **Q3.** How many times does the loop on lines 26 to 28 run, and why does it stop?

### S02 (`s02_reserve.wzi`)

- **Q1.** After the call on line 26 returns `Err`, what are `bolts.count` and the length
  of `bolts.log`?
- **Q2.** What does `before` hold on line 28?
- **Q3.** On line 30, which happens first: reading `sizes.len()` or the push?

### S03 (`s03_cart.wzi`)

- **Q1.** On line 37, what do `cart.total` and `cart.total()` each refer to?
- **Q2.** On line 38, which `len` does each call run?
- **Q3.** On line 39, which `get` does each call run?
- **Q4.** Does line 40 panic?

### S04 (`s04_window.wzi`)

- **Q1.** In what order are the two arguments on line 17 evaluated?
- **Q2.** Which of the calls labeled `a` to `f` on lines 22 and 23 run, and in what order?
- **Q3.** What values do `by` and `floor` take in the calls on lines 26 and 27?

### S05 (`s05_retry.wzi`)

- **Q1.** Which functions exercise `io`, according to the compiler?
- **Q2.** On line 14, whose effect clause is `uses io`?
- **Q3.** When does the text `main try 1` print: during line 28, line 30, or line 31?
- **Q4.** Can `report` or `main` suspend (park the task), according to the compiler's
  summary of each function?

### S06 (`s06_lease.wzi`)

- **Q1.** `quote` never calls `print` or `close`. Why does it need `uses io`?
- **Q2.** Why does `extend` need `uses io`?
- **Q3.** When is the lease in `quote` released, relative to the `quote 60` line?
- **Q4.** What does line 29 do, and when is the lease in `renew` released?

### S07 (`s07_snapshot.wzi`)

- **Q1.** Which values of `config` and `tags[0]` does the task started on line 15 see?
- **Q2.** Can a task change the parent's `config`?
- **Q3.** What does the second `early.join()` on line 22 do?
- **Q4.** Which lines can suspend the main task?

### S08 (`s08_crates.wzi`)

- **Q1.** After line 19, who owns the crate?
- **Q2.** `pack` never prints. Why does it need `uses io`?
- **Q3.** When is `second` (line 28) closed?
- **Q4.** What happens to the crate labeled `cloth`, and when?
- **Q5.** Does any `send` in this program suspend?

### S09 (`s09_backlog.wzi`)

- **Q1.** Does `fill(roomy, 2)` on line 18 suspend?
- **Q2.** On line 25, when does `tight.send(7)` complete?
- **Q3.** Does either `sum.join()` on line 27 suspend, and what does each return?
- **Q4.** What happens on line 30?
- **Q5.** Can `checksum` suspend? Can it be interrupted by the scheduler?

### S10 (`s10_failover.wzi`)

- **Q1.** What happens to the task started on line 33 when the task started on line 36
  fails?
- **Q2.** Which lines of `main` after line 36 run?
- **Q3.** In what order are the two sessions closed, and by which task?

### S11 (`s11_mirrors.wzi`)

- **Q1.** Does the `Err` from the `north` task cancel the other tasks?
- **Q2.** On line 21, what runs when `parse_int` fails, and what does `fetch_text` return?
- **Q3.** When does `south sent 21` print relative to the lines `main` prints?

### S12 (`s12_teardown.wzi`)

- **Q1.** When line 27 fails, which handles are closed, and in what order?
- **Q2.** What do `rig.lights.len()` on line 42 and `tally(rig.lights)` on line 43 each do
  to the lights, and when are they closed?
- **Q3.** Which handles are closed at the end of the `if let` block (line 44), and in what
  order?

### S13 (`s13_batches.wzi`)

- **Q1.** What happens to the batch created on line 25 when `continue` runs on line 27?
- **Q2.** What happens to it when `break` runs on line 31? Is batch 4 ever created?
- **Q3.** On line 43, which prints first: `commit 12` or `committed 3 rows`?
- **Q4.** What happens to the batches left in `pending`, and in what order?

### S14 (`s14_renders.wzi`)

- **Q1.** Nobody joins `dawn` (line 23). What happens to its frame, and when?
- **Q2.** In `preview`, when is each `draft` frame discarded?
- **Q3.** Does `render` exercise `io`, according to the compiler?

### S15 (`s15_spinner.wzi`)

- **Q1.** The loop on lines 19 to 21 never waits on anything. What happens to the task
  running it when line 34 panics?
- **Q2.** Does `close` (lines 6 to 13) run to completion for the spinner's lock? Can the
  `send` on line 9 suspend?
- **Q3.** Which lines of `main` after line 34 run?

### S16 (`s16_postings.wzi`)

- **Q1.** After line 30, what is `books.entries`?
- **Q2.** Line 32 panics. What entries does the `books` ledger hold when it is closed, and
  which function's frame closes it?
- **Q3.** Which ledger is closed first?
- **Q4.** `total` only reads the ledger. Why does it need `uses io`?
