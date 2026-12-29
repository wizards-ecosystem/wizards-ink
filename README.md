<h1 align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/assets/brand/ink-logo-dark.png">
    <img src="docs/assets/brand/ink-logo.png" alt="The Wizard's Ink, home of Wizzy" width="420">
  </picture>
</h1>

Wizzy is a programming language for backend and userland software, built on one thesis:

> **Value semantics with no ownership syntax, compiler-optimized reuse, effects that follow what
> code captures, capabilities as values, structured concurrency and a queryable compiler, designed
> as one system, give a language that is safe by construction, simple to read and fast enough for
> long-lived software.**

[The vision](docs/vision.md) explains why those parts belong together.

## A program

Two tasks read through a read-only view of one directory; the one that reaches outside it is
refused, and the audit closes when `main` ends with no cleanup code at any exit.

```wzi
// file: examples/site/stock.txt pear 2, fig 5, pear 3, plum lots, fig 1
import std.fs

resource Audit {
    entries: List<String>
}

fn close(audit: Audit) uses io {
    let Audit(entries) = audit
    print("audit closed with {entries.len()} entries")
}

fn peek(handed: Delegated<fs.Dir>, name: String) -> String uses fs.read {
    match receive(handed).read_text(name) {
        Ok(text) => "{name} holds {text.split(",").len()} orders"
        Err(error) => "{name}: {error}"
    }
}

fn main(caps: Caps) -> Result<(), fs.Error> uses fs.read, io {
    var audit = Audit(entries: [])
    let site = try fs.read_only(caps, "examples/site")
    scope {
        let inside = spawn peek(delegate(site), "stock.txt")
        let outside = spawn peek(delegate(site), "../../README.md")
        audit.entries.push(inside.join())
        audit.entries.push(outside.join())
    }
    print(audit.entries.join("\n"))
    Ok(())
}
```

```text
$ wzi run examples/site/audit.wzi
stock.txt holds 5 orders
../../README.md: Denied(the capability you hold does not include fs.read; it holds fs.read beneath its directory, which does not hold "../../README.md")
audit closed with 2 entries
$ wzi run examples/site/audit.wzi --allow io
error: this program uses fs.read, which you did not allow
  = help: add --allow fs.read, or drop the flags for an open launch
```

The program's first line is a comment the corpus test runner reads: it seeds the run with
`examples/site/stock.txt` holding that text, and the checkout holds the same file. Run from
another directory, `try` returns `NotFound("examples/site")` and the audit still closes.

## What the compiler carries

- **Values, not references.** Passing a value gives the receiver its own copy, `inout` is the
  one way to change a caller's variable, and there is no lifetime syntax; `tested` by the
  [refusal programs](crates/wizc/tests/programs/refusals/).
- **Cleanup and tasks have a place in the text.** A resource closes once where its block ends, on
  every exit, and a task cannot outlive its `scope`; `tested` on the VM by
  [host_files.rs](crates/wizc/tests/host_files.rs) and
  [supervise.rs](crates/wizc/tests/supervise.rs).
- **Authority is inferred and narrowed.** A launch that grants less than the inferred effects is
  refused before `main`, and capability values narrow the root `Caps`, so a package holds only what
  it is handed. The compiler and the runtime enforce this inside the process; `tested` on Linux
  ([M2](docs/declarations/m2.md)).
- **Two engines, one meaning.** `wzi run` executes on a bytecode VM and `wzi build` links a
  standalone executable on x86-64 Linux; `tested` by the [corpus](crates/wizc/tests/corpus.rs), which
  compares the VM with native code on each program.
- **The compiler answers questions.** One query engine serves the command line, the editor and other
  tools: put `???` in a program and ask which type, effects and names fit there.

[STATUS.md](STATUS.md) lists every capability with its evidence, and
[ROADMAP.md](ROADMAP.md#program-map) says what comes next.

## Install and run

On x86-64 Linux with GNU libc, install Git, [rustup](https://rustup.rs/), Python 3.11 or
newer, a C compiler and `musl-tools`. See [installation](site/src/content/docs/learn/installation.md)
for other systems. From a fresh checkout, build the compiler, linker and runtime together.

```sh
git clone https://github.com/wizards-ecosystem/wizards-ink
cd wizards-ink
python3 scripts/toolchain.py "$HOME/.local/wizzy"
export PATH="$HOME/.local/wizzy/bin:$PATH"
wzi run examples/site/audit.wzi
```

Then start a project from the directory where you keep your projects:

```sh
wzi new hello_wizzy
cd hello_wizzy
wzi test --deny-all
wzi run --allow io
wzi build --output hello
./hello
```

One test passes and both runs print `Hello, Wizzy!`.
[Your first project](site/src/content/docs/learn/first-project.md) continues from there.

## Where to go next

- [Evaluate Wizzy in ten minutes](docs/evaluate.md) runs four programs with their expected output and
  shows how the parts connect.
- [Writing Wizzy](docs/wizzy.md) teaches the language on one page. The
  [specification](docs/spec/README.md) gives the exact rules.
- Working with an agent? Start with `wzi skill show` and the
  documentation index at [llms.txt](https://wizzylang.org/llms.txt). The
  [agent guide](site/src/content/docs/guides/agents.mdx) shows how to ask the compiler what
  belongs in a typed hole and walks through the repair.
- The [documentation map](docs/README.md) points to each subsystem.
  Read [CONTRIBUTING.md](CONTRIBUTING.md) and [GOVERNANCE.md](GOVERNANCE.md) to contribute.
  [SUPPORT.md](SUPPORT.md) and [SECURITY.md](SECURITY.md) explain how to ask for help or report an issue.

Wizzy is licensed under [MIT](LICENSE-MIT) OR [Apache-2.0](LICENSE-APACHE), at your option. The
[trademark policy](TRADEMARK.md) governs the names "Wizzy" and "The Wizard's Ink", the `wzi`
command and the logo.
