//! `wzi repl` — a session is a program that keeps growing.
//!
//! There is no second evaluator here and no special "REPL semantics". Each
//! entry is appended to one accumulating source file, the whole thing is
//! checked exactly as `wzi check` would check it, and the **new** instructions
//! run on the registers the last entry left behind. So a binding is an ordinary
//! `let`, a function is an ordinary `fn`, an error is the diagnostic you would
//! have got from a file, and nothing that already ran runs twice
//! ([docs/design/tooling.md]).

use std::io::Write;

use crate::check::world::ValueDef;
use crate::diagnostics::Severity;
use crate::interp::{ModuleUnit, render_panic};
use crate::project::{self, ModuleData};
use crate::vm::{self, exec::Slot};

/// One accumulating program, plus the machine state its statements have built.
pub struct Repl {
    /// Items — `fn`, `struct`, `enum`, `let` at the top — in the order given.
    items: Vec<String>,
    /// Statements inside `fn main()`, likewise.
    statements: Vec<String>,
    registers: Vec<Slot>,
    /// How many values the session has shown, so each gets its own name.
    values: u32,
    /// The clause `main` has earned. It is shown, never compiled: an entry
    /// that adds an effect would be rejected by a clause it does not have yet.
    clause: String,
}

pub enum Answer {
    /// Nothing to say: an item, or a statement with no value.
    Quiet,
    /// The program does not check. These are exactly `wzi check`'s words.
    Rejected(String),
    /// It ran and printed this.
    Printed(String),
    /// It ran and panicked.
    Panicked(String),
}

impl Repl {
    pub fn new() -> Repl {
        Repl {
            items: Vec::new(),
            statements: Vec::new(),
            registers: Vec::new(),
            values: 0,
            clause: String::new(),
        }
    }

    /// Feeds one entry — one line, or a block that took several — to the
    /// session.
    pub fn feed(&mut self, entry: &str) -> Answer {
        let entry = entry.trim_end();
        if entry.trim().is_empty() {
            return Answer::Quiet;
        }
        if is_item(entry) {
            return self.add_item(entry);
        }
        // A statement is a statement. An *expression* is the one the compiler
        // complains about, and the complaint is exactly the signal: a value
        // nobody used is a value worth showing.
        match self.add(&[entry.to_string()]) {
            Answer::Rejected(report) if report.contains("unused-result") => {
                self.values += 1;
                let name = format!("_{}", self.values);
                let bind = format!("let {name} = {entry}");
                match self.add(&[bind.clone(), format!("print(\"{{{name}}}\")")]) {
                    // No text form: keep the binding, which is still worth
                    // having, and say nothing.
                    Answer::Rejected(_) => self.add(&[bind]),
                    answer => answer,
                }
            }
            answer => answer,
        }
    }

    fn add_item(&mut self, entry: &str) -> Answer {
        self.items.push(entry.to_string());
        match self.compile() {
            Ok(built) => {
                self.clause = built.clause;
                Answer::Quiet
            }
            Err(report) => {
                self.items.pop();
                Answer::Rejected(report)
            }
        }
    }

    fn add(&mut self, entries: &[String]) -> Answer {
        let before = self.statements.len();
        self.statements.extend(entries.iter().cloned());
        let built = match self.compile() {
            Ok(built) => built,
            Err(report) => {
                self.statements.truncate(before);
                return Answer::Rejected(report);
            }
        };
        let Built {
            modules,
            checked,
            program,
            main,
            spans,
            clause,
        } = built;
        let units: Vec<ModuleUnit> = modules
            .iter()
            .map(|m| ModuleUnit {
                name: m.name.clone(),
                path: m.path.clone(),
                source: &m.source,
                ast: &m.lowered.module,
            })
            .collect();

        // Where this entry begins: the first instruction compiled from source
        // at or after it. Every opcode carries the span it came from, so the
        // boundary is a fact about the program rather than a guess — and
        // register numbers, which shift as a session gains bindings, do not
        // come into it.
        let at = self.offset_of(before);
        let from = spans
            .iter()
            .position(|span| span.start >= at)
            .unwrap_or(spans.len());

        let mut out = Vec::new();
        let mut machine = vm::Vm::new(&program, &checked, vec!["repl".to_string()], &mut out);
        // The entry runs on a copy: a failed one leaves the session exactly as
        // it was, bindings included.
        let outcome = machine.resume_main(main, from, self.registers.clone());
        let printed = String::from_utf8_lossy(&out).into_owned();
        match outcome {
            Ok(registers) => {
                self.registers = registers;
                self.clause = clause;
                if printed.is_empty() {
                    Answer::Quiet
                } else {
                    Answer::Printed(printed)
                }
            }
            Err(panic) => {
                // A failed entry leaves the session exactly as it was.
                self.statements.truncate(before);
                Answer::Panicked(format!("{printed}{}", render_panic(&panic, &units)))
            }
        }
    }

    /// The session as one file, which is what makes every answer here the same
    /// answer a file would have got.
    pub fn source(&self) -> String {
        self.render(&self.statements)
    }

    /// The byte offset where statement `index` begins in the rendered source.
    fn offset_of(&self, index: usize) -> u32 {
        let mut text = String::new();
        for item in &self.items {
            text.push_str(item);
            text.push_str("\n\n");
        }
        text.push_str("fn main() {\n");
        for statement in &self.statements[..index] {
            text.push_str("    ");
            text.push_str(statement);
            text.push('\n');
        }
        text.push_str("    ");
        text.len() as u32
    }

    fn render(&self, statements: &[String]) -> String {
        self.render_with(statements, &self.clause)
    }

    fn render_with(&self, statements: &[String], clause: &str) -> String {
        let mut text = String::new();
        for item in &self.items {
            text.push_str(item);
            text.push_str("\n\n");
        }
        text.push_str("fn main()");
        if !clause.is_empty() {
            text.push(' ');
            text.push_str(clause);
        }
        text.push_str(" {\n");
        for statement in statements {
            text.push_str("    ");
            text.push_str(statement);
            text.push('\n');
        }
        text.push_str("}\n");
        text
    }

    fn compile(&self) -> Result<Built, String> {
        self.compile_with(&self.statements)
    }

    fn compile_with(&self, statements: &[String]) -> Result<Built, String> {
        let source = self.render_with(statements, "");
        let modules = vec![project::analyze_source("repl", "repl.wzi", source)];
        let syntax = modules[0].syntax_diagnostics();
        if let Some(first) = syntax.first() {
            return Err(crate::diagnostics::render(
                first,
                "repl",
                &modules[0].source,
            ));
        }
        let checked = project::check_modules(&modules, 0);
        // `main` has no `uses` clause, and a session should not be nagged into
        // writing one it cannot see, so effect diagnostics about it are the
        // one thing filtered out.
        let complaints: Vec<String> = checked.module_tables[0]
            .diagnostics
            .iter()
            .filter(|d| d.severity == Severity::Error && !is_main_effect(d.code))
            .map(|d| crate::diagnostics::render(d, "repl", &modules[0].source))
            .collect();
        if !complaints.is_empty() {
            return Err(complaints.join("\n\n"));
        }
        let units: Vec<ModuleUnit> = modules
            .iter()
            .map(|m| ModuleUnit {
                name: m.name.clone(),
                path: m.path.clone(),
                source: &m.source,
                ast: &m.lowered.module,
            })
            .collect();
        let program = vm::compile(&checked, &units);
        let Some(ValueDef::Fn(main)) = checked.world.module(checked.entry).values.get("main")
        else {
            return Err("the session lost its `main`".to_string());
        };
        let main = *main;
        let spans = program.body(program.fns[main.0 as usize]).spans.clone();
        // What `main` has earned, rendered the way `wzi fix` would write it.
        let clause = checked.world.effects.clause(
            &checked
                .world
                .effects
                .canonical(&checked.effects.fns[main.0 as usize].ground),
        );
        drop(units);
        Ok(Built {
            modules,
            checked,
            program,
            main,
            spans,
            clause,
        })
    }
}

struct Built {
    modules: Vec<ModuleData>,
    checked: crate::check::Checked,
    program: crate::vm::Program,
    main: crate::check::types::FnId,
    /// One span per instruction, so the next entry can find where it begins.
    spans: Vec<crate::span::Span>,
    /// The clause `main` has earned by now.
    clause: String,
}

impl Default for Repl {
    fn default() -> Self {
        Repl::new()
    }
}

/// A session's `main` claims no effects, so the two clause diagnostics about it
/// are noise rather than news.
fn is_main_effect(code: &str) -> bool {
    matches!(
        code,
        "missing-effect" | "dead-effect" | "uncanonical-effects"
    )
}

/// Whether an entry is still open — a brace, paren or bracket it has not
/// closed — so the session should keep reading before it decides anything.
pub fn incomplete(text: &str) -> bool {
    use crate::syntax::token::TokenKind as T;
    let mut depth = 0i32;
    for token in &crate::syntax::lexer::lex(text).tokens {
        match token.kind {
            T::LBrace | T::LParen | T::LBracket => depth += 1,
            T::RBrace | T::RParen | T::RBracket => depth -= 1,
            _ => {}
        }
    }
    depth > 0
}

/// Whether an entry declares something rather than doing something.
fn is_item(entry: &str) -> bool {
    let head = entry.trim_start();
    for keyword in [
        "fn ",
        "pub ",
        "struct ",
        "enum ",
        "resource ",
        "import ",
        "effect ",
        "test ",
    ] {
        if head.starts_with(keyword) {
            return true;
        }
    }
    // A top-level `let` is a constant; inside `main` it is a binding. The
    // difference is a value the session can compute, so it stays a binding.
    false
}

/// Runs a session over a reader and a writer.
pub fn run(input: &mut dyn std::io::BufRead, out: &mut dyn Write) -> std::io::Result<()> {
    let mut repl = Repl::new();
    writeln!(
        out,
        "Wizzy {} — :help for commands",
        env!("CARGO_PKG_VERSION")
    )?;
    let mut line = String::new();
    let mut entry = String::new();
    loop {
        write!(out, "{}", if entry.is_empty() { "> " } else { "... " })?;
        out.flush()?;
        line.clear();
        if input.read_line(&mut line)? == 0 {
            writeln!(out)?;
            return Ok(());
        }
        if !entry.is_empty() {
            entry.push('\n');
        }
        entry.push_str(line.trim_end_matches(['\r', '\n']));
        // A block takes as many lines as it takes.
        if incomplete(&entry) {
            continue;
        }
        let entry = std::mem::take(&mut entry);
        let entry = entry.as_str();
        match entry.trim() {
            ":quit" | ":q" => return Ok(()),
            ":source" => {
                write!(out, "{}", repl.source())?;
                continue;
            }
            ":help" => {
                writeln!(
                    out,
                    ":source  the session as one file\n:quit    leave\n\nAnything else is Wizzy: a declaration is remembered, a statement runs, an\nexpression runs and prints."
                )?;
                continue;
            }
            _ => {}
        }
        match repl.feed(entry) {
            Answer::Quiet => {}
            Answer::Printed(text) => write!(out, "{text}")?,
            Answer::Rejected(report) => writeln!(out, "{report}")?,
            Answer::Panicked(report) => writeln!(out, "{report}")?,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn printed(repl: &mut Repl, entry: &str) -> String {
        match repl.feed(entry) {
            Answer::Printed(text) => text,
            Answer::Quiet => String::new(),
            Answer::Rejected(report) => panic!("rejected `{entry}`:\n{report}"),
            Answer::Panicked(report) => panic!("panicked on `{entry}`:\n{report}"),
        }
    }

    fn rejected(repl: &mut Repl, entry: &str) -> String {
        match repl.feed(entry) {
            Answer::Rejected(report) => report,
            other => panic!(
                "expected `{entry}` to be rejected, got {}",
                match other {
                    Answer::Printed(text) => format!("output {text:?}"),
                    Answer::Quiet => "silence".to_string(),
                    Answer::Panicked(report) => format!("a panic:\n{report}"),
                    Answer::Rejected(_) => unreachable!(),
                }
            ),
        }
    }

    #[test]
    fn a_binding_outlives_the_entry_that_made_it() {
        let mut repl = Repl::new();
        assert_eq!(printed(&mut repl, "let n = 21"), "");
        assert_eq!(printed(&mut repl, "n * 2"), "42\n");
        assert_eq!(printed(&mut repl, "n"), "21\n");
    }

    #[test]
    fn nothing_that_already_ran_runs_twice() {
        let mut repl = Repl::new();
        assert_eq!(printed(&mut repl, "print(\"once\")"), "once\n");
        assert_eq!(printed(&mut repl, "print(\"twice\")"), "twice\n");
        assert_eq!(printed(&mut repl, "print(\"thrice\")"), "thrice\n");
    }

    #[test]
    fn a_declaration_joins_the_session() {
        let mut repl = Repl::new();
        assert_eq!(
            printed(&mut repl, "fn twice(x: Int) -> Int {\n    x * 2\n}"),
            ""
        );
        assert_eq!(printed(&mut repl, "twice(21)"), "42\n");
    }

    #[test]
    fn a_statement_that_changes_a_binding_is_remembered() {
        let mut repl = Repl::new();
        printed(&mut repl, "var total = 0");
        printed(&mut repl, "for i in 1..=3 {\n    total += i\n}");
        assert_eq!(printed(&mut repl, "total"), "6\n");
    }

    #[test]
    fn a_rejected_entry_leaves_the_session_alone() {
        let mut repl = Repl::new();
        printed(&mut repl, "let n = 1");
        let report = rejected(&mut repl, "nope");
        assert!(report.contains("unknown-name"), "{report}");
        assert_eq!(printed(&mut repl, "n"), "1\n");
    }

    #[test]
    fn a_panicking_entry_rolls_the_session_back() {
        let mut repl = Repl::new();
        printed(&mut repl, "var total = 7");
        match repl.feed("1 / 0") {
            Answer::Panicked(report) => assert!(report.contains("division by zero"), "{report}"),
            _ => panic!("expected a panic"),
        }
        assert_eq!(printed(&mut repl, "total"), "7\n");
    }

    #[test]
    fn a_diagnostic_is_the_compilers_own_words() {
        let mut repl = Repl::new();
        let report = rejected(&mut repl, "\"a\" + 1");
        assert!(report.contains("no-string-plus"), "{report}");
    }

    #[test]
    fn a_session_is_a_file_you_could_have_written() {
        let mut repl = Repl::new();
        printed(&mut repl, "fn twice(x: Int) -> Int {\n    x * 2\n}");
        printed(&mut repl, "let n = 21");
        printed(&mut repl, "twice(n)");
        let source = repl.source();
        assert!(source.contains("fn twice(x: Int) -> Int"));
        assert!(source.contains("let n = 21"));
        assert!(source.contains("fn main()"));
        // And it is a real program: checking it says nothing.
        let modules = vec![crate::project::analyze_source("s", "s.wzi", source)];
        let checked = crate::project::check_modules(&modules, 0);
        assert!(!checked.has_errors());
    }

    #[test]
    fn a_block_takes_as_many_lines_as_it_takes() {
        assert!(incomplete("for i in 1..=3 {"));
        assert!(incomplete("fn f() {\n    1"));
        assert!(!incomplete("fn f() {\n    1\n}"));
        assert!(!incomplete("let n = 1"));
        // A brace inside a string is text, not structure.
        assert!(!incomplete("print(\"{n}\")"));
    }

    #[test]
    fn a_value_with_no_text_form_is_still_bound() {
        let mut repl = Repl::new();
        printed(&mut repl, "let f = fn(x: Int) -> Int { x }");
        // A closure has no `Show`, so there is nothing to print — but the
        // binding is worth keeping.
        assert_eq!(printed(&mut repl, "f(41) + 1"), "42\n");
    }
}
