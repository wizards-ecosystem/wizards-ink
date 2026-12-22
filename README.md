<h1 align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/assets/brand/ink-logo-dark.png">
    <img src="docs/assets/brand/ink-logo.png" alt="The Wizard's Ink, home of Wizzy" width="420">
  </picture>
</h1>

Wizzy is an experimental programming language built on one thesis:

> **Value semantics with no ownership syntax, compiler-optimized reuse, effects that follow what
> code captures, capabilities as values, structured concurrency and a queryable compiler, designed
> as one system, give a language that is safe by construction, simple to read and fast enough for
> long-lived software.**

[The vision](docs/vision.md) explains why those parts belong together, what would prove the
thesis wrong and where Wizzy expects to lose.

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
  refused before `main`, and capability values narrow the root `Caps`; `tested` on one Linux host
  ([M2](docs/declarations/m2.md)). The ambient operations remain, so a program that takes no
  `Caps` is still ambient, and this is not an operating-system sandbox.

## Status

Wizzy is experimental and not for production use. [STATUS.md](STATUS.md) states
what works today, where it stops and the evidence for each; [ROADMAP.md](ROADMAP.md#program-map)
says what comes next.

## Install and run

Published toolchains, for x86-64 Linux only, are on
[GitHub Releases](https://github.com/wizards-ecosystem/wizards-ink/releases). Where that page lists
none, or on another system, build from the checkout. You need Git, [rustup](https://rustup.rs/)
and a system linker ([installation](site/src/content/docs/learn/installation.md)):

```sh
git clone https://github.com/wizards-ecosystem/wizards-ink
cd wizards-ink
cargo install --path crates/wzi --locked
wzi run examples/site/audit.wzi
```

Then start a project from the directory where you keep your projects:

```sh
wzi new hello_wizzy
cd hello_wizzy
wzi test --deny-all
wzi run --allow io
```

One test passes and the program prints `Hello, Wizzy!`.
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
