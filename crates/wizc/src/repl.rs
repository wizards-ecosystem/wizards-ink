//! `wzi repl`: a session is a program that keeps growing.
//!
//! There is no second evaluator here and no special "REPL semantics". Each
//! entry is appended to one accumulating source file, the whole thing is
//! checked exactly as `wzi check` would check it, and the **new** instructions
//! run on the locals the last entry left behind. So a binding is an ordinary
//! `let`, a function is an ordinary `fn`, an error is the diagnostic you would
//! have got from a file, and nothing that already ran runs twice
//! ([docs/design/tooling.md]).
//!
//! The session has exactly one rule of its own: a name written again **takes
//! over**, and what held it is renamed rather than lost. Wizzy has no
//! shadowing, which is right in a file and wrong at a prompt, where every
//! session is an experiment. Renaming rather than deleting is what keeps
//! `:source` a file that does what the session did: the statements that ran
//! against the old value still run against it.

use std::fmt;
use std::io::Write;

use crate::RootDatabase;
use crate::authority::{Allowance, AllowanceError};
use crate::check::world::ValueDef;
use crate::compiler_control::materialize::{
    OwnedText, finish_owned, retire_owned_text, retire_text, text_eq,
};
use crate::compiler_control::{CompilerError, CompilerProfile, CompilerRequest};
use crate::db::SourceFile;
use crate::diagnostics::{Diagnostic, Severity};
use crate::execution::ExecutionProfile;
use crate::interp::{ModuleUnit, Panic, render_panic};
use crate::project::{self, ModuleData};
use crate::vm::{self, exec::MainState};

/// One accumulating program, plus the machine state its statements have built.
pub struct Repl {
    /// Items (`fn`, `struct`, `enum`, `let` at the top) in the order given.
    items: Vec<String>,
    /// Statements inside `fn main()`, likewise.
    statements: Vec<String>,
    state: MainState,
    closure_declarations: Vec<RetainedClosureDeclaration>,
    /// How many values the session has shown, so each gets its own name.
    values: u32,
    /// The canonical clause `main` has earned. Each candidate is first checked
    /// without it to infer the clause, then compiled with it.
    clause: String,
    /// One seed for the whole session, so a session that draws from
    /// `std.random` replays the same way twice.
    seed: u64,
    /// The launch attenuation `run` applies to `main`, applied to every entry.
    allowance: Allowance,
    profile: ExecutionProfile,
    last_failure: Option<Panic>,
}

impl Repl {
    pub fn new() -> Self {
        Self::with_profile(ExecutionProfile::default())
    }

    #[must_use]
    pub fn with_profile(profile: ExecutionProfile) -> Self {
        Self {
            items: Vec::new(),
            statements: Vec::new(),
            state: MainState::default(),
            closure_declarations: Vec::new(),
            values: 0,
            clause: String::new(),
            seed: crate::interp::eval::fresh_seed(),
            allowance: Allowance::default(),
            profile,
            last_failure: None,
        }
    }

    /// A session that may do only what `--allow` granted. Grant names are
    /// checked against the effects the empty session knows, which is all of them.
    pub fn with_grants(allow: &[String], deny_all: bool) -> Result<Self, ReplError> {
        Self::with_grants_and_profile(allow, deny_all, ExecutionProfile::default())
    }

    pub fn with_grants_and_profile(
        allow: &[String],
        deny_all: bool,
        profile: ExecutionProfile,
    ) -> Result<Self, ReplError> {
        let mut repl = Self::with_profile(profile);
        let request = CompilerRequest::new(CompilerProfile::default());
        let db = RootDatabase::default();
        let built = repl.compile(&request, &db)?;
        repl.allowance = Allowance::parse(&built.checked.world, allow, deny_all)
            .map_err(ReplError::Allowance)?;
        request.try_publish().map_err(ReplError::Compiler)?;
        Ok(repl)
    }

    pub fn last_failure(&self) -> Option<&Panic> {
        self.last_failure.as_ref()
    }

    /// Feeds one entry (one line, or a block that took several) to the
    /// session.
    pub fn feed(&mut self, entry: &str) -> Result<Answer, CompilerError> {
        let request = CompilerRequest::new(CompilerProfile::default());
        let db = RootDatabase::default();
        self.feed_with_request(entry, &request, &db)
    }

    /// The session as one file, which is what makes every answer here the same
    /// answer a file would have got.
    ///
    /// Canonically formatted, because it is a file you can save: what the
    /// session accumulates is line-oriented, and only the formatter knows how
    /// a multi-line entry should sit inside `main`.
    pub fn source(&self) -> Result<String, CompilerError> {
        let request = CompilerRequest::new(CompilerProfile::default());
        let db = RootDatabase::default();
        let source = self.source_with_request(&request, &db)?;
        request.try_publish()?;
        Ok(source)
    }

    fn compile(&self, request: &CompilerRequest, db: &RootDatabase) -> Result<Built, CompileError> {
        self.compile_with(&self.items, &self.statements, request, db)
    }

    fn feed_with_request(
        &mut self,
        entry: &str,
        request: &CompilerRequest,
        db: &RootDatabase,
    ) -> Result<Answer, CompilerError> {
        let values = self.values;
        let previous_failure = self.last_failure.take();
        let result = self
            .feed_candidate(entry, request, db)
            .and_then(|answer| match answer {
                EntryAnswer::Prepared(answer) => {
                    request.try_publish()?;
                    Ok(answer)
                }
                EntryAnswer::Published(answer) => Ok(answer),
            });
        if result.is_err() {
            self.values = values;
            self.last_failure = previous_failure;
        }
        result
    }

    fn source_with_request(
        &self,
        request: &CompilerRequest,
        db: &RootDatabase,
    ) -> Result<String, CompilerError> {
        let text =
            self.render_with_request(&self.items, &self.statements, &self.clause, request)?;
        let formatted = crate::fmt::format_with_request(request, db, &text);
        prepare_repl_source_answer(request, text, formatted)
    }

    /// Compiles as one use of `db`, so the check reads the analyses
    /// `repl_modules` made instead of computing them again.
    fn compile_with(
        &self,
        items: &[String],
        statements: &[String],
        request: &CompilerRequest,
        db: &RootDatabase,
    ) -> Result<Built, CompileError> {
        db.with_database(|_| self.compile_in_use(items, statements, request, db))
    }

    fn feed_candidate(
        &mut self,
        entry: &str,
        request: &CompilerRequest,
        db: &RootDatabase,
    ) -> Result<EntryAnswer, CompilerError> {
        self.last_failure = None;
        let entry = entry.trim_end();
        if entry.trim().is_empty() {
            return Ok(EntryAnswer::Prepared(Answer::Quiet));
        }
        // A leading continuation cannot be attached after the previous entry
        // has run. Use the accepted trailing form to keep the entry open.
        if !self.statements.is_empty()
            && let Some((first, flush_right)) = first_kind(request, db, entry)?
            && crate::syntax::parser::continues_before(first, flush_right)
        {
            let text = request.prepare_text(
                "error: this line continues the entry before it, and that one has already run\n  \
                 = help: end the previous line with the operator so the session buffers it",
            )?;
            return Ok(EntryAnswer::Prepared(Answer::Rejected(Rejection::bare(
                text,
            ))));
        }
        if is_item(entry) {
            return self.add_item(entry, request, db);
        }
        // A statement is a statement. An *expression* is the one the compiler
        // complains about, and the complaint is exactly the signal: a value
        // nobody used is a value worth showing.
        match self.add(&[entry.to_string()], request, db)? {
            EntryAnswer::Prepared(Answer::Rejected(why)) if why.code == Some("unused-result") => {
                self.values += 1;
                let name = format!("_result{}", self.values);
                let bind = format!("let {name} = {entry}");
                match self.add(
                    &[bind.clone(), format!("print(\"{{{name}}}\")")],
                    request,
                    db,
                )? {
                    // No text form: keep the binding, which is still worth
                    // having, and say nothing.
                    EntryAnswer::Prepared(Answer::Rejected(_)) => self.add(&[bind], request, db),
                    answer => Ok(answer),
                }
            }
            answer => Ok(answer),
        }
    }

    fn render_with_request(
        &self,
        items: &[String],
        statements: &[String],
        clause: &str,
        request: &CompilerRequest,
    ) -> Result<String, CompilerError> {
        let mut text = OwnedText::default();
        for item in items {
            text.append(request.control(), item)?;
            text.append(request.control(), "\n\n")?;
        }
        text.append(request.control(), "fn main()")?;
        if !clause.is_empty() {
            text.append(request.control(), " ")?;
            text.append(request.control(), clause)?;
        }
        text.append(request.control(), " {\n")?;
        for statement in statements {
            text.append(request.control(), "    ")?;
            text.append(request.control(), statement)?;
            text.append(request.control(), "\n")?;
        }
        text.append(request.control(), "}\n")?;
        request.poll()?;
        Ok(text.into_inner())
    }

    fn compile_in_use(
        &self,
        items: &[String],
        statements: &[String],
        request: &CompilerRequest,
        db: &RootDatabase,
    ) -> Result<Built, CompileError> {
        let source = self.render_with_request(items, statements, "", request)?;
        let modules = repl_modules(request, db, source)?;
        let inferred_result = (|| -> Result<_, CompileError> {
            if let Some((code, text)) = render_repl_syntax_diagnostics(request, &modules[0])? {
                return Err(Rejection::new(code, text, None).into());
            }
            // Before anything about types: a `return` in the session's `main`
            // would end the session, and the session keeps going. A valid session
            // never holds one, so finding one means this entry wrote it, which
            // is worth saying whether or not the entry also fails to check.
            if returns_from_main(&modules[0].lowered.module) {
                let text = request.prepare_text(
                    "error: `return` would end the session, which keeps going: bind the value instead",
                )?;
                return Err(Rejection::bare(text).into());
            }
            let inferred = project::check_modules_with_request(request, db, &modules, 0)?;
            let inferred = inferred.prepare_temporary(request.control())?;
            let inferred_main = inferred
                .world
                .module(inferred.entry)
                .values
                .get("main")
                .and_then(ValueDef::sole_fn)
                .ok_or(CompilerError::Invalidated)?;
            let main_span = inferred.world.fn_info(inferred_main).span;
            // The generated `main` is deliberately bare during inference. Its one
            // provisional missing-effect diagnostic is replaced by the inferred
            // canonical clause below; effect errors on user-written items remain
            // ordinary errors.
            let mut complaints = inferred.module_tables[0].diagnostics.iter().filter(|d| {
                d.severity == Severity::Error
                    && !(d.code == "missing-effect" && d.span == main_span)
            });
            if let Some(lead) = complaints.next() {
                // The first code leads, so deciding what an entry *was* is a test
                // on the diagnostic rather than on the prose that renders it.
                let text = render_repl_diagnostics(
                    request,
                    &modules[0],
                    std::iter::once(lead).chain(complaints),
                )?;
                let taken = if matches!(lead.code, "duplicate-binding" | "duplicate-name") {
                    Some(request.format_temporary_text(format_args!(
                        "{}",
                        lead.span.text(&modules[0].source)
                    ))?)
                } else {
                    None
                };
                return Err(Rejection::new(lead.code, text, taken).into());
            }
            let ground = &inferred.effects.fns[inferred_main.0 as usize].ground;
            let withheld = self.allowance.missing(&inferred.world, ground);
            if !withheld.is_empty() {
                let text = prepare_allowance_rejection(request, &withheld)?;
                return Err(Rejection::bare(text).into());
            }
            let clause = inferred
                .world
                .effects
                .clause(&inferred.world.effects.canonical(ground));
            Ok((inferred, clause))
        })();
        let (inferred, clause) = match inferred_result {
            Ok(inferred) => inferred,
            Err(error) => return finish_repl_modules(request, modules, Err(error)),
        };

        // Execution accepts only the exact, error-free checked program. When
        // `main` earned authority, rebuild the same session with that clause
        // written into its source rather than compiling an intentionally
        // incomplete inference pass.
        let (modules, checked) = if clause.is_empty() {
            (modules, inferred)
        } else {
            finish_repl_modules(request, modules, Ok(()))?;
            drop(inferred);
            let source = self.render_with_request(items, statements, &clause, request)?;
            let modules = repl_modules(request, db, source)?;
            let checked_result = (|| -> Result<_, CompileError> {
                let checked = project::check_modules_with_request(request, db, &modules, 0)?;
                let checked = checked.prepare_temporary(request.control())?;
                let mut complaints = checked.module_tables[0]
                    .diagnostics
                    .iter()
                    .filter(|diagnostic| diagnostic.severity == Severity::Error);
                if let Some(lead) = complaints.next() {
                    let text = render_repl_diagnostics(
                        request,
                        &modules[0],
                        std::iter::once(lead).chain(complaints),
                    )?;
                    return Err(Rejection::new(lead.code, text, None).into());
                }
                Ok(checked)
            })();
            let checked = match checked_result {
                Ok(checked) => checked,
                Err(error) => return finish_repl_modules(request, modules, Err(error)),
            };
            (modules, checked)
        };
        let compiled = (|| -> Result<_, CompileError> {
            let units: Vec<ModuleUnit<'_>> = modules.iter().map(|m| m.unit()).collect();
            let program = match vm::compile(&checked, &units) {
                Ok(program) => program,
                Err(error) => {
                    let text = prepare_vm_compile_rejection(request, &error)?;
                    return Err(Rejection::bare(text).into());
                }
            };
            let main = checked
                .world
                .module(checked.entry)
                .values
                .get("main")
                .and_then(ValueDef::sole_fn)
                .ok_or(CompilerError::Invalidated)?;
            let body = program.body(program.fns[main.0 as usize]);
            let spans = body.spans.clone();
            Ok((program, main, spans))
        })();
        let (program, main, spans) = match compiled {
            Ok(compiled) => compiled,
            Err(error) => return finish_repl_modules(request, modules, Err(error)),
        };
        let modules = PreparedReplModules::new(request, modules)?;
        Ok(Built {
            modules,
            checked,
            program,
            main,
            spans,
            clause,
            renamed: None,
        })
    }

    fn add_item(
        &mut self,
        entry: &str,
        request: &CompilerRequest,
        db: &RootDatabase,
    ) -> Result<EntryAnswer, CompilerError> {
        let kept = self.items.len();
        self.items.push(entry.to_string());
        let built = match self.prepare_entry(request, db, kept, self.statements.len()) {
            Ok(built) => built,
            Err(error) => {
                self.items.truncate(kept);
                return match error {
                    CompileError::Rejected(report) => {
                        Ok(EntryAnswer::Prepared(Answer::Rejected(report)))
                    }
                    CompileError::Compiler(error) => Err(error),
                };
            }
        };
        let declarations =
            match prepare_closure_declarations(request, &self.closure_declarations, &built.program)
            {
                Ok(declarations) => declarations,
                Err(error) => {
                    self.items.truncate(kept);
                    return match error {
                        CompileError::Rejected(report) => {
                            Ok(EntryAnswer::Prepared(Answer::Rejected(report)))
                        }
                        CompileError::Compiler(error) => Err(error),
                    };
                }
            };
        if let Err(error) = request.try_publish() {
            self.items.truncate(kept);
            return Err(error);
        }
        self.closure_declarations = declarations;
        self.commit_rename(built.renamed);
        self.clause = built.clause;
        Ok(EntryAnswer::Published(Answer::Quiet))
    }

    fn add(
        &mut self,
        entries: &[String],
        request: &CompilerRequest,
        db: &RootDatabase,
    ) -> Result<EntryAnswer, CompilerError> {
        let before = self.statements.len();
        self.statements.extend(entries.iter().cloned());
        let built = match self.prepare_entry(request, db, self.items.len(), before) {
            Ok(built) => built,
            Err(error) => {
                self.statements.truncate(before);
                return match error {
                    CompileError::Rejected(report) => {
                        Ok(EntryAnswer::Prepared(Answer::Rejected(report)))
                    }
                    CompileError::Compiler(error) => Err(error),
                };
            }
        };
        let Built {
            modules,
            checked,
            program,
            main,
            spans,
            clause,
            renamed,
        } = built;
        let declarations =
            match prepare_closure_declarations(request, &self.closure_declarations, &program) {
                Ok(declarations) => declarations,
                Err(error) => {
                    self.statements.truncate(before);
                    return match error {
                        CompileError::Rejected(report) => {
                            Ok(EntryAnswer::Prepared(Answer::Rejected(report)))
                        }
                        CompileError::Compiler(error) => Err(error),
                    };
                }
            };
        let units: Vec<ModuleUnit<'_>> = modules.iter().map(|m| m.unit()).collect();

        // Where this entry begins: the first instruction compiled from source
        // at or after it. Every opcode carries the span it came from, so the
        // boundary is a fact about the program rather than a guess, and
        // register numbers, which shift as a session gains bindings, do not
        // come into it.
        let (items, statements) = renamed
            .as_ref()
            .map_or((&self.items, &self.statements), |renamed| {
                (&renamed.items, &renamed.statements)
            });
        let at = match Self::offset_of_with_request(items, statements, before, &clause, request) {
            Ok(at) => at,
            Err(error) => {
                self.statements.truncate(before);
                return Err(error);
            }
        };
        let from = spans.iter().position(|span| span.start >= at);
        if let Err(error) = request.try_publish() {
            self.statements.truncate(before);
            return Err(error);
        }
        self.commit_rename(renamed);
        // An entry that compiles to nothing (a comment) has nothing to run.
        let Some(from) = from else {
            self.closure_declarations = declarations;
            self.clause = clause;
            return Ok(EntryAnswer::Published(Answer::Quiet));
        };

        let mut out = Vec::new();
        let outcome = {
            let mut stderr = Vec::new();
            let mut driver = crate::runtime::ProductionDriver::new(
                vec!["repl".to_string()],
                self.seed,
                &mut out,
                &mut stderr,
            );
            // Hydration gives the entry its own runtime cells: a failed one leaves
            // the session exactly as it was, bindings included.
            let outcome =
                match vm::Vm::new_with_profile(&program, &checked, &mut driver, self.profile) {
                    Ok(mut machine) => Ok(machine.resume_main(main, from, &self.state)),
                    Err(error) => Err(error),
                };
            crate::runtime::RuntimeDriver::finish(&mut driver);
            outcome
        };
        let outcome = match outcome {
            Ok(outcome) => outcome,
            Err(error) => {
                self.statements.truncate(before);
                return Ok(EntryAnswer::Published(Answer::Rejected(Rejection::bare(
                    format!("error: {error}"),
                ))));
            }
        };
        let printed = String::from_utf8_lossy(&out).into_owned();
        Ok(EntryAnswer::Published(match outcome {
            Ok(state) => {
                self.closure_declarations = declarations;
                self.state = state;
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
                let report = format!("{printed}{}", render_panic(&panic, &units));
                self.last_failure = Some(*panic);
                Answer::Panicked(report)
            }
        }))
    }

    fn prepare_entry(
        &self,
        request: &CompilerRequest,
        db: &RootDatabase,
        items: usize,
        statements: usize,
    ) -> Result<Built, CompileError> {
        match self.compile(request, db) {
            Err(CompileError::Rejected(mut report)) => {
                let replacement = self.take_over(&report, items, statements, request, db);
                report.retire_taken_with_request(request)?;
                replacement?.ok_or(CompileError::Rejected(report))
            }
            result => result,
        }
    }

    fn commit_rename(&mut self, renamed: Option<Renamed>) {
        if let Some(renamed) = renamed {
            self.items = renamed.items;
            self.statements = renamed.statements;
        }
    }

    /// The byte offset where statement `index` begins in the rendered source.
    fn offset_of_with_request(
        items: &[String],
        statements: &[String],
        index: usize,
        clause: &str,
        request: &CompilerRequest,
    ) -> Result<u32, CompilerError> {
        let mut text = OwnedText::default();
        for item in items {
            text.append(request.control(), item)?;
            text.append(request.control(), "\n\n")?;
        }
        text.append(request.control(), "fn main()")?;
        if !clause.is_empty() {
            text.append(request.control(), " ")?;
            text.append(request.control(), clause)?;
        }
        text.append(request.control(), " {\n")?;
        for statement in &statements[..index] {
            text.append(request.control(), "    ")?;
            text.append(request.control(), statement)?;
            text.append(request.control(), "\n")?;
        }
        text.append(request.control(), "    ")?;
        let text = text.into_inner();
        let offset =
            u32::try_from(text.len()).map_err(|_| request.fail(CompilerError::Invalidated));
        finish_owned(request.control(), text, offset, |meter, text| {
            retire_text(meter, text)
        })
    }

    /// Lets a new entry take a name the session already holds, by renaming
    /// what held it everywhere it was written before this entry.
    ///
    /// A name already in use is a mistake in a file and an experiment at a
    /// prompt, where a session is a thing being rewritten. The old value is
    /// still there under its new name: the statements that used it ran
    /// against it, and rewriting their history to say otherwise would make
    /// `:source` a file that does something else.
    ///
    /// `None` when the entry was refused for any other reason, or when the
    /// rename does not make the session compile: then the original refusal
    /// stands, which is the honest answer rather than a second one about a
    /// name nobody wrote.
    fn take_over(
        &self,
        report: &Rejection,
        items: usize,
        statements: usize,
        request: &CompilerRequest,
        db: &RootDatabase,
    ) -> Result<Option<Built>, CompilerError> {
        let Some(taken) = report.taken.as_deref() else {
            return Ok(None);
        };
        let fresh = self.fresh_name(taken, request, db)?;
        let result = (|| {
            let mut renamed_items = self.items.clone();
            let mut renamed_statements = self.statements.clone();
            for text in renamed_items[..items]
                .iter_mut()
                .chain(renamed_statements[..statements].iter_mut())
            {
                *text = rename(text, taken, &fresh, request, db)?;
            }
            let mut built =
                match self.compile_with(&renamed_items, &renamed_statements, request, db) {
                    Ok(built) => built,
                    Err(CompileError::Rejected(mut report)) => {
                        report.retire_taken_with_request(request)?;
                        return Ok(None);
                    }
                    Err(CompileError::Compiler(error)) => return Err(error),
                };
            built.renamed = Some(Renamed {
                items: renamed_items,
                statements: renamed_statements,
            });
            Ok(Some(built))
        })();
        finish_owned(request.control(), fresh, result, |meter, fresh| {
            retire_text(meter, fresh)
        })
    }

    /// A name like `x1` that the session does not already use anywhere.
    fn fresh_name(
        &self,
        name: &str,
        request: &CompilerRequest,
        db: &RootDatabase,
    ) -> Result<String, CompilerError> {
        let source = self.render_with_request(&self.items, &self.statements, "", request)?;
        let result = (|| {
            let lexed = lex(request, db, &source)?;
            let mut n = 1u64;
            loop {
                let candidate = request.format_temporary_text(format_args!("{name}{n}"))?;
                let mut used = false;
                for token in &lexed.tokens {
                    request.work(1)?;
                    if token.kind == crate::syntax::token::TokenKind::Ident
                        && text_eq(request.control(), token.span.text(&source), &candidate)?
                    {
                        used = true;
                        break;
                    }
                }
                if !used {
                    return Ok(candidate);
                }
                retire_owned_text(request.control(), candidate)?;
                n = n
                    .checked_add(1)
                    .ok_or_else(|| request.fail(CompilerError::Invalidated))?;
            }
        })();
        finish_owned(request.control(), source, result, |meter, source| {
            retire_text(meter, source)
        })
    }
}

impl fmt::Debug for Repl {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("Repl").finish_non_exhaustive()
    }
}

impl Default for Repl {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Debug)]
struct RetainedClosureDeclaration {
    site: (crate::check::types::ModuleId, crate::ast::ClosureId),
    /// Whether this is the site's body planned for `Copy` type arguments.
    copy: bool,
    params: Vec<crate::vm::code::ParamDecl>,
    captures: Vec<crate::vm::code::CaptureDecl>,
}

/// Why an entry was refused: the code the session decides on, and the prose a
/// person reads.
///
/// Two fields rather than one string. Deciding what an entry *was* is a test on
/// the diagnostic, and the code used to reach `feed` glued to the front of the
/// rendered text with a NUL between them, to be split apart again: structured
/// data flattened into a string and re-parsed, in a compiler whose diagnostics
/// are structured data first. It also could not survive a message containing a
/// NUL, which a Wizzy string literal may hold.
#[derive(Debug)]
pub struct Rejection {
    /// The leading diagnostic's code, when a diagnostic produced this.
    pub code: Option<&'static str>,
    pub text: String,
    /// The name the entry could not have, when the session already holds it.
    /// Read from the diagnostic's span rather than out of the prose that
    /// renders it: which name is taken is a fact, and facts travel as facts.
    taken: Option<String>,
}

impl Rejection {
    fn new(code: &'static str, text: String, taken: Option<String>) -> Self {
        Self {
            code: Some(code),
            text,
            taken,
        }
    }

    /// A refusal that is the session's own rule rather than a diagnostic.
    fn bare(text: String) -> Self {
        Self {
            code: None,
            text,
            taken: None,
        }
    }

    fn retire_taken_with_request(
        &mut self,
        request: &CompilerRequest,
    ) -> Result<(), CompilerError> {
        match self.taken.take() {
            Some(taken) => retire_owned_text(request.control(), taken),
            None => request.poll(),
        }
    }
}

impl fmt::Display for Rejection {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.text)
    }
}

#[derive(Debug)]
pub enum ReplError {
    Allowance(AllowanceError),
    Compiler(CompilerError),
    Rejected(Rejection),
}

impl From<CompileError> for ReplError {
    fn from(error: CompileError) -> Self {
        match error {
            CompileError::Compiler(error) => Self::Compiler(error),
            CompileError::Rejected(error) => Self::Rejected(error),
        }
    }
}

impl fmt::Display for ReplError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Allowance(AllowanceError::Scoped(grant)) => {
                write!(formatter, "scoped grant `{grant}` is not supported")
            }
            Self::Allowance(AllowanceError::Unknown(effect)) => {
                write!(formatter, "unknown effect `{effect}`")
            }
            Self::Compiler(error) => error.fmt(formatter),
            Self::Rejected(error) => error.fmt(formatter),
        }
    }
}

impl std::error::Error for ReplError {}

enum CompileError {
    Compiler(CompilerError),
    Rejected(Rejection),
}

impl From<CompilerError> for CompileError {
    fn from(error: CompilerError) -> Self {
        Self::Compiler(error)
    }
}

impl From<Rejection> for CompileError {
    fn from(error: Rejection) -> Self {
        Self::Rejected(error)
    }
}

#[derive(Debug)]
pub enum Answer {
    /// Nothing to say: an item, or a statement with no value.
    Quiet,
    /// The program does not check. These are exactly `wzi check`'s words.
    Rejected(Rejection),
    /// It ran and printed this.
    Printed(String),
    /// It ran and panicked.
    Panicked(String),
}

enum EntryAnswer {
    Prepared(Answer),
    Published(Answer),
}

#[must_use = "keep the prepared module collection alive until its last use"]
struct PreparedReplModules {
    values: Vec<ModuleData>,
}

impl PreparedReplModules {
    fn new(request: &CompilerRequest, values: Vec<ModuleData>) -> Result<Self, CompilerError> {
        let retirement = request.poll().and_then(|()| {
            project::charge_module_data_collection_retirement_walk(request, &values)
        });
        match retirement {
            Ok(()) => Ok(Self { values }),
            Err(error) => {
                drop(values);
                Err(error)
            }
        }
    }
}

impl std::ops::Deref for PreparedReplModules {
    type Target = [ModuleData];

    fn deref(&self) -> &Self::Target {
        &self.values
    }
}

#[must_use = "publish or drop the prepared REPL build"]
struct Built {
    modules: PreparedReplModules,
    checked: crate::check::PreparedTemporaryChecked,
    program: crate::vm::Program,
    main: crate::check::types::FnId,
    /// One span per instruction, so the next entry can find where it begins.
    spans: Vec<crate::span::Span>,
    /// The clause `main` has earned by now.
    clause: String,
    renamed: Option<Renamed>,
}

struct Renamed {
    items: Vec<String>,
    statements: Vec<String>,
}

/// Whether an entry is still open (a brace, paren or bracket it has not
/// closed) so the session should keep reading before it decides anything.
pub fn incomplete(text: &str) -> Result<bool, CompilerError> {
    let request = CompilerRequest::new(CompilerProfile::default());
    let db = RootDatabase::default();
    let incomplete = incomplete_with_request(&request, &db, text)?;
    request.try_publish()?;
    Ok(incomplete)
}

/// Runs a session over a reader and a writer.
pub fn run(
    mut repl: Repl,
    input: &mut dyn std::io::BufRead,
    out: &mut dyn Write,
) -> std::io::Result<()> {
    writeln!(
        out,
        "Wizzy {}. :help for commands",
        env!("CARGO_PKG_VERSION")
    )?;
    let mut line = String::new();
    let mut entry = String::new();
    let mut request = CompilerRequest::new(CompilerProfile::default());
    let mut db = RootDatabase::default();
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
        match incomplete_with_request(&request, &db, &entry) {
            Ok(true) => continue,
            Ok(false) => {}
            Err(error) => {
                writeln!(out, "error[{}]: {error}", error.code())?;
                entry.clear();
                request = CompilerRequest::new(CompilerProfile::default());
                db = RootDatabase::default();
                continue;
            }
        }
        let entry = std::mem::take(&mut entry);
        let current_request = std::mem::replace(
            &mut request,
            CompilerRequest::new(CompilerProfile::default()),
        );
        let current_db = std::mem::take(&mut db);
        let entry = entry.as_str();
        match entry.trim() {
            ":quit" | ":q" => return Ok(()),
            ":source" => {
                let source = repl
                    .source_with_request(&current_request, &current_db)
                    .and_then(|source| {
                        current_request.try_publish()?;
                        Ok(source)
                    });
                match source {
                    Ok(source) => write!(out, "{source}")?,
                    Err(error) => writeln!(out, "error[{}]: {error}", error.code())?,
                }
                continue;
            }
            ":help" => {
                writeln!(
                    out,
                    ":source  the session as one file\n:quit    leave\n\nAnything else is Wizzy: a declaration is remembered, a statement runs, an\nexpression runs and prints. A name written again takes over, and what held\nit keeps its value under a new one."
                )?;
                continue;
            }
            _ => {}
        }
        match repl.feed_with_request(entry, &current_request, &current_db) {
            Ok(Answer::Quiet) => {}
            Ok(Answer::Printed(text)) => write!(out, "{text}")?,
            Ok(Answer::Rejected(report)) => writeln!(out, "{report}")?,
            Ok(Answer::Panicked(report)) => writeln!(out, "{report}")?,
            Err(error) => writeln!(out, "error[{}]: {error}", error.code())?,
        }
    }
}

fn prepare_repl_source_answer(
    request: &CompilerRequest,
    fallback: String,
    formatted: Result<String, crate::fmt::FormatError>,
) -> Result<String, CompilerError> {
    let answer = match formatted {
        Ok(formatted) => {
            let answer = request.prepare_text(&formatted);
            finish_owned(request.control(), formatted, answer, |meter, text| {
                retire_text(meter, text)
            })
        }
        Err(crate::fmt::FormatError::Diagnostics(diagnostics)) => {
            let answer = request.prepare_text(&fallback);
            finish_repl_diagnostics(request, diagnostics, answer)
        }
        Err(crate::fmt::FormatError::Compiler(error)) => Err(error),
    };
    finish_owned(request.control(), fallback, answer, |meter, fallback| {
        retire_text(meter, fallback)
    })
}

/// The first significant token of an entry, and whether it touches what
/// follows it, which is what tells a leading `-` from a negation.
fn first_kind(
    request: &CompilerRequest,
    db: &RootDatabase,
    entry: &str,
) -> Result<Option<(crate::syntax::token::TokenKind, bool)>, CompilerError> {
    use crate::syntax::token::TokenKind as T;
    let significant = |k: &T| {
        !matches!(
            k,
            T::Whitespace | T::Newline | T::Comment | T::DocComment | T::Eof
        )
    };
    let lexed = lex(request, db, entry)?;
    let tokens = &lexed.tokens;
    let Some(at) = tokens.iter().position(|t| significant(&t.kind)) else {
        return Ok(None);
    };
    let flush_right = tokens.get(at + 1).is_some_and(|t| significant(&t.kind));
    Ok(Some((tokens[at].kind, flush_right)))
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
        "opaque ",
        "import ",
        "effect ",
        "test ",
        "interface ",
        "conform ",
    ] {
        if head.starts_with(keyword) {
            return true;
        }
    }
    // A top-level `let` is a constant; inside `main` it is a binding. The
    // difference is a value the session can compute, so it stays a binding.
    false
}

fn repl_modules(
    request: &CompilerRequest,
    db: &RootDatabase,
    source: String,
) -> Result<Vec<ModuleData>, CompileError> {
    project::admit_module_data_owner(request)?;
    let module = project::analyze_source_with_request(request, db, "repl", "repl.wzi", source)?;
    project::admit_module_data_collection_owner(request)?;
    let mut initial = Vec::new();
    let mut initial_capacity = 0;
    request.push_vec(&mut initial, &mut initial_capacity, module)?;
    Ok(project::with_prelude_with_request(request, db, initial)?)
}

fn render_repl_syntax_diagnostics(
    request: &CompilerRequest,
    module: &ModuleData,
) -> Result<Option<(&'static str, String)>, CompilerError> {
    let diagnostics = module.syntax_diagnostics_with_budget(request.control())?;
    let rendered = match diagnostics.first() {
        Some(first) => render_repl_diagnostics(request, module, diagnostics.iter())
            .map(|text| Some((first.code, text))),
        None => Ok(None),
    };
    finish_repl_diagnostics(request, diagnostics, rendered)
}

/// Closure and task returns belong to separate bodies.
fn returns_from_main(module: &crate::ast::Module) -> bool {
    use crate::ast::ExprKind;

    let mut pending: Vec<_> = module
        .items
        .iter()
        .rev()
        .filter_map(|item| match item {
            crate::ast::Item::Fn(def) if def.name.text == "main" => Some(def.body),
            _ => None,
        })
        .collect();
    while let Some(expr) = pending.pop() {
        match &module.expr(expr).kind {
            ExprKind::Return(_) => return true,
            ExprKind::Closure { .. } | ExprKind::Spawn(_) => {}
            _ => pending.extend(module.expression_children(expr).into_iter().rev()),
        }
    }
    false
}

fn render_repl_diagnostics<'diagnostics>(
    request: &CompilerRequest,
    module: &ModuleData,
    diagnostics: impl IntoIterator<Item = &'diagnostics Diagnostic>,
) -> Result<String, CompilerError> {
    let source = crate::diagnostics::Source::new_with_request(request, "repl", &module.source)?;
    let rendered = request.run_external_callback(|| {
        let mut answer = request.answer()?;
        let mut first = true;
        for diagnostic in diagnostics {
            request.work(1)?;
            if !first {
                answer.push_str("\n\n")?;
            }
            source.render_into_with_request(diagnostic, &mut answer)?;
            first = false;
        }
        answer.finish()
    });
    source.retire_with_request().and(rendered)
}

fn prepare_allowance_rejection(
    request: &CompilerRequest,
    withheld: &[String],
) -> Result<String, CompilerError> {
    let mut answer = request.answer()?;
    answer.push_str("error: this entry uses ")?;
    for (index, effect) in withheld.iter().enumerate() {
        if index != 0 {
            answer.push_str(", ")?;
        }
        answer.push_str(effect)?;
    }
    answer.push_str(", which the session was not allowed\n  = help: start the session with ")?;
    for (index, effect) in withheld.iter().enumerate() {
        if index != 0 {
            answer.push_str(" ")?;
        }
        answer.push_str("--allow ")?;
        answer.push_str(effect)?;
    }
    answer.push_str(" to grant it")?;
    answer.finish()
}

fn finish_repl_modules<R>(
    request: &CompilerRequest,
    modules: Vec<ModuleData>,
    result: Result<R, CompileError>,
) -> Result<R, CompileError> {
    finish_owned(request.control(), modules, result, |_, modules| {
        project::charge_module_data_collection_retirement_walk(request, modules)
    })
}

fn prepare_vm_compile_rejection(
    request: &CompilerRequest,
    error: &impl std::fmt::Display,
) -> Result<String, CompilerError> {
    let mut answer = request.answer()?;
    answer.push_str("error: ")?;
    answer.push_format(format_args!("{error}"))?;
    answer.finish()
}

fn prepare_closure_declarations(
    request: &CompilerRequest,
    previous: &[RetainedClosureDeclaration],
    program: &crate::vm::Program,
) -> Result<Vec<RetainedClosureDeclaration>, CompileError> {
    use crate::compiler_control::materialize::{Budget, RetirementPermit, reserve_vec};
    let meter = request.control();
    for declaration in previous {
        meter.lookup(12)?;
        meter.work((declaration.params.len() + declaration.captures.len()) as u64)?;
        let bodies = if declaration.copy {
            &program.copy_closure_bodies
        } else {
            &program.closure_bodies
        };
        let compatible = bodies
            .get(&(declaration.site.0.0, declaration.site.1))
            .is_some_and(|id| {
                let body = program.body(*id);
                body.params == declaration.params && body.captures == declaration.captures
            });
        if !compatible {
            let text =
                prepare_vm_compile_rejection(request, &"a retained closure's declaration changed")?;
            return Err(Rejection::bare(text).into());
        }
    }
    meter.nodes(1)?;
    let mut declarations = RetirementPermit::new(meter, 1)?.create(Vec::new);
    reserve_vec(
        meter,
        declarations.as_mut(),
        &mut 0,
        program.closure_bodies.len() + program.copy_closure_bodies.len(),
    )?;
    for (index, body) in program.bodies().iter().enumerate() {
        meter.work(1)?;
        let Some(site) = body.site else { continue };
        let copy = program
            .copy_of
            .contains_key(&crate::vm::code::BodyId(index as u32));
        meter.nodes(3)?;
        let owner = RetirementPermit::new(
            meter,
            3 + body.params.len() as u64 + body.captures.len() as u64,
        )?;
        let mut params = RetirementPermit::new(meter, 1)?.create(Vec::new);
        reserve_vec(meter, params.as_mut(), &mut 0, body.params.len())?;
        for &param in &body.params {
            meter.work(1)?;
            params.as_mut().push(param);
        }
        let mut captures = RetirementPermit::new(meter, 1)?.create(Vec::new);
        reserve_vec(meter, captures.as_mut(), &mut 0, body.captures.len())?;
        for &capture in &body.captures {
            meter.work(1)?;
            captures.as_mut().push(capture);
        }
        let declaration = owner.create(|| RetainedClosureDeclaration {
            site,
            copy,
            params: params.into_inner(),
            captures: captures.into_inner(),
        });
        meter.poll()?;
        declarations.as_mut().push(declaration.into_inner());
    }
    meter.work(2)?;
    for declaration in previous.iter().chain(declarations.as_ref().iter()) {
        meter.work(3 + declaration.params.len() as u64 + declaration.captures.len() as u64)?;
    }
    meter.poll()?;
    Ok(declarations.into_inner())
}

/// Rewrites every occurrence of `from` in one entry.
///
/// Over tokens, not over text: a comment or a string that happens to hold the
/// word is prose, and an interpolation hole is code, so `"{x}"` is renamed and
/// `"x"` is not. Renaming every identifier of a given spelling at once renames
/// a coarser set than resolution would (a parameter elsewhere with the same
/// name goes with it) which is still the same program, because it renames
/// that name's every occurrence too. `fresh_name` is what makes it safe.
fn rename(
    entry: &str,
    from: &str,
    to: &str,
    request: &CompilerRequest,
    db: &RootDatabase,
) -> Result<String, CompilerError> {
    use crate::syntax::token::TokenKind as T;
    let mut out = OwnedText::default();
    let mut at = 0usize;
    for token in &lex(request, db, entry)?.tokens {
        request.work(1)?;
        if token.kind != T::Ident || !text_eq(request.control(), token.span.text(entry), from)? {
            continue;
        }
        out.append(request.control(), &entry[at..token.span.start as usize])?;
        out.append(request.control(), to)?;
        at = token.span.end as usize;
    }
    out.append(request.control(), &entry[at..])?;
    request.poll()?;
    Ok(out.into_inner())
}

fn lex(
    request: &CompilerRequest,
    db: &RootDatabase,
    source: &str,
) -> Result<std::sync::Arc<crate::syntax::lexer::Lexed>, CompilerError> {
    request.admit_source("repl.wzi", source)?;
    db.with_database(|db| {
        let file = SourceFile::new(
            request,
            db,
            request.control().copy_text("repl.wzi")?,
            request.control().copy_text(source)?,
        )?;
        request.lex(db, file)
    })
}

fn incomplete_with_request(
    request: &CompilerRequest,
    db: &RootDatabase,
    text: &str,
) -> Result<bool, CompilerError> {
    use crate::syntax::token::TokenKind as T;
    let lexed = lex(request, db, text)?;
    let multiline_opens = lexed
        .tokens
        .iter()
        .filter(|token| token.kind == T::StringOpen && token.span.text(text).ends_with("\"\"\""))
        .count();
    let multiline_closes = lexed
        .tokens
        .iter()
        .filter(|token| token.kind == T::StringClose && token.span.text(text) == "\"\"\"")
        .count();
    if multiline_opens > multiline_closes {
        return Ok(true);
    }
    let kinds: Vec<T> = lexed
        .tokens
        .iter()
        .map(|t| t.kind)
        .filter(|k| {
            !matches!(
                k,
                T::Whitespace | T::Newline | T::Comment | T::DocComment | T::Eof
            )
        })
        .collect();
    let mut depth = 0i32;
    for kind in &kinds {
        match kind {
            T::LBrace | T::LParen | T::LBracket => depth += 1,
            T::RBrace | T::RParen | T::RBracket => depth -= 1,
            _ => {}
        }
    }
    // Rule 1: inside an open delimiter.
    if depth > 0 {
        return Ok(true);
    }
    // Rule 2: ending on something that continues the line. Bracket depth was
    // the whole test here, which is one of the four rules
    // [spec/01](../../../docs/spec/01-lexical.md) states, so `let x = 1 +`
    // was a finished entry the session then complained about.
    if kinds
        .last()
        .is_some_and(|k| crate::syntax::parser::continues_after(*k))
    {
        return Ok(true);
    }
    // Rule 4, and the block every item body needs: a declaration is finished
    // when its body is, not when its parentheses balance. `fn f()` on its own
    // is a header waiting for `-> Int` or `{`.
    let head = kinds.iter().find(|k| **k != T::Pub).copied();
    if matches!(
        head,
        Some(
            T::Fn
                | T::Test
                | T::Struct
                | T::Enum
                | T::Resource
                | T::Opaque
                | T::Interface
                | T::Conform
        )
    ) {
        return Ok(!kinds.contains(&T::RBrace));
    }
    Ok(false)
}

fn finish_repl_diagnostics<R, E>(
    request: &CompilerRequest,
    diagnostics: Vec<Diagnostic>,
    result: Result<R, E>,
) -> Result<R, E>
where
    E: From<CompilerError>,
{
    finish_owned(request.control(), diagnostics, result, |_, diagnostics| {
        crate::diagnostics::charge_retirement_walk_with_request(request, diagnostics)
    })
}

#[cfg(test)]
mod tests;
