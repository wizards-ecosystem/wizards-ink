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
    closure_declarations: Vec<RetainedClosureDecl>,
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

#[derive(Debug)]
struct RetainedClosureDecl {
    site: (crate::check::types::ModuleId, crate::ast::ClosureId),
    /// Whether this is the site's body planned for `Copy` type arguments.
    copy: bool,
    params: Vec<crate::vm::code::ParamDecl>,
    captures: Vec<crate::vm::code::CaptureDecl>,
}

fn prepare_closure_declarations(
    request: &CompilerRequest,
    previous: &[RetainedClosureDecl],
    program: &crate::vm::Program,
) -> Result<Vec<RetainedClosureDecl>, CompileError> {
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
        let declaration = owner.create(|| RetainedClosureDecl {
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
    fn new(code: &'static str, text: String, taken: Option<String>) -> Rejection {
        Rejection {
            code: Some(code),
            text,
            taken,
        }
    }

    /// A refusal that is the session's own rule rather than a diagnostic.
    fn bare(text: String) -> Rejection {
        Rejection {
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

impl std::fmt::Display for Rejection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.text)
    }
}

#[derive(Debug)]
pub enum ReplError {
    Allowance(AllowanceError),
    Compiler(CompilerError),
    Rejected(Rejection),
}

impl std::fmt::Display for ReplError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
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

impl From<CompileError> for ReplError {
    fn from(error: CompileError) -> Self {
        match error {
            CompileError::Compiler(error) => Self::Compiler(error),
            CompileError::Rejected(error) => Self::Rejected(error),
        }
    }
}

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

impl Repl {
    pub fn new() -> Repl {
        Self::with_profile(ExecutionProfile::default())
    }

    pub fn with_profile(profile: ExecutionProfile) -> Repl {
        Repl {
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
    pub fn with_grants(allow: &[String], deny_all: bool) -> Result<Repl, ReplError> {
        Self::with_grants_and_profile(allow, deny_all, ExecutionProfile::default())
    }

    pub fn with_grants_and_profile(
        allow: &[String],
        deny_all: bool,
        profile: ExecutionProfile,
    ) -> Result<Repl, ReplError> {
        let mut repl = Repl::with_profile(profile);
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

    fn commit_rename(&mut self, renamed: Option<Renamed>) {
        if let Some(renamed) = renamed {
            self.items = renamed.items;
            self.statements = renamed.statements;
        }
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
        let units: Vec<ModuleUnit> = modules.iter().map(|m| m.unit()).collect();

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

    fn compile(&self, request: &CompilerRequest, db: &RootDatabase) -> Result<Built, CompileError> {
        self.compile_with(&self.items, &self.statements, request, db)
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
            let units: Vec<ModuleUnit> = modules.iter().map(|m| m.unit()).collect();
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

fn finish_repl_modules<R>(
    request: &CompilerRequest,
    modules: Vec<ModuleData>,
    result: Result<R, CompileError>,
) -> Result<R, CompileError> {
    finish_owned(request.control(), modules, result, |_, modules| {
        project::charge_module_data_collection_retirement_walk(request, modules)
    })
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

fn prepare_vm_compile_rejection(
    request: &CompilerRequest,
    error: &impl std::fmt::Display,
) -> Result<String, CompilerError> {
    let mut answer = request.answer()?;
    answer.push_str("error: ")?;
    answer.push_format(format_args!("{error}"))?;
    answer.finish()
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

fn render_repl_diagnostics<'a>(
    request: &CompilerRequest,
    module: &ModuleData,
    diagnostics: impl IntoIterator<Item = &'a Diagnostic>,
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

impl Default for Repl {
    fn default() -> Self {
        Repl::new()
    }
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

/// Whether an entry is still open (a brace, paren or bracket it has not
/// closed) so the session should keep reading before it decides anything.
pub fn incomplete(text: &str) -> Result<bool, CompilerError> {
    let request = CompilerRequest::new(CompilerProfile::default());
    let db = RootDatabase::default();
    let incomplete = incomplete_with_request(&request, &db, text)?;
    request.try_publish()?;
    Ok(incomplete)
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compiler_control::{CompilerLimits, CompilerUsage};

    fn exact_profile(usage: CompilerUsage) -> CompilerProfile {
        CompilerLimits {
            source_bytes: CompilerLimits::V1.source_bytes,
            operation_source_bytes: usage.operation_source_bytes,
            modules: usage.modules,
            import_edges: usage.import_edges,
            program_targets: usage.program_targets,
            work: usage.work,
            storage: usage.storage,
            diagnostics: usage.diagnostics,
            answer_bytes: usage.answer_bytes,
        }
        .validate()
        .unwrap()
    }

    fn return_rejection(request: &CompilerRequest) -> Result<Rejection, CompilerError> {
        let repl = Repl::new();
        let statements = ["return".to_string()];
        match repl.compile_with(&[], &statements, request, &RootDatabase::default()) {
            Err(CompileError::Rejected(report)) => Ok(report),
            Err(CompileError::Compiler(error)) => Err(error),
            Ok(_) => panic!("return must be rejected by the session"),
        }
    }

    #[test]
    fn literal_session_rejections_obey_the_answer_boundary() {
        const LEADING: &str = "error: this line continues the entry before it, and that one has already run\n  = help: end the previous line with the operator so the session buffers it";
        const RETURN: &str =
            "error: `return` would end the session, which keeps going: bind the value instead";

        let mut measured_repl = Repl::new();
        measured_repl.statements.push("let n = 1".to_string());
        let measured = CompilerRequest::new(CompilerProfile::default());
        let Answer::Rejected(report) = measured_repl
            .feed_with_request("    && true", &measured, &RootDatabase::default())
            .unwrap()
        else {
            panic!("a leading continuation must be rejected");
        };
        assert_eq!(report.text, LEADING);
        let leading_usage = measured.usage();
        assert_eq!(leading_usage.answer_bytes, LEADING.len() as u64);

        let mut exact_repl = Repl::new();
        exact_repl.statements.push("let n = 1".to_string());
        let exact = CompilerRequest::new(exact_profile(leading_usage));
        let Answer::Rejected(report) = exact_repl
            .feed_with_request("    && true", &exact, &RootDatabase::default())
            .unwrap()
        else {
            panic!("a leading continuation must be rejected");
        };
        assert_eq!(report.text, LEADING);
        assert_eq!(exact.usage(), leading_usage);

        let mut one_under_repl = Repl::new();
        one_under_repl.statements.push("let n = 1".to_string());
        let one_under = CompilerRequest::new(exact_profile(CompilerUsage {
            answer_bytes: leading_usage.answer_bytes - 1,
            ..leading_usage
        }));
        let error = one_under_repl
            .feed_with_request("    && true", &one_under, &RootDatabase::default())
            .err()
            .expect("one answer byte below the leading-continuation report");
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert_eq!(one_under_repl.statements, ["let n = 1"]);
        assert_eq!(one_under.try_publish(), Err(error));

        let measured = CompilerRequest::new(CompilerProfile::default());
        let report = return_rejection(&measured).unwrap();
        assert_eq!(report.text, RETURN);
        let return_usage = measured.usage();
        assert_eq!(return_usage.answer_bytes, RETURN.len() as u64);
        measured.try_publish().unwrap();

        let exact = CompilerRequest::new(exact_profile(return_usage));
        assert_eq!(return_rejection(&exact).unwrap().text, RETURN);
        assert_eq!(exact.usage(), return_usage);
        exact.try_publish().unwrap();

        let one_under = CompilerRequest::new(exact_profile(CompilerUsage {
            answer_bytes: return_usage.answer_bytes - 1,
            ..return_usage
        }));
        let error = return_rejection(&one_under).unwrap_err();
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert_eq!(one_under.try_publish(), Err(error));

        let cancelled = CompilerRequest::new(CompilerProfile::default());
        assert!(cancelled.cancel_handle().cancel());
        assert_eq!(
            return_rejection(&cancelled).unwrap_err(),
            CompilerError::Cancelled
        );
        assert_eq!(cancelled.try_publish(), Err(CompilerError::Cancelled));
    }

    #[test]
    fn allowance_rejection_streams_one_bounded_answer() {
        let withheld = ["fs.read".to_string(), "io".to_string()];
        let expected = "error: this entry uses fs.read, io, which the session was not allowed\n  = help: start the session with --allow fs.read --allow io to grant it";

        let measured = CompilerRequest::new(CompilerProfile::default());
        assert_eq!(
            prepare_allowance_rejection(&measured, &withheld).unwrap(),
            expected
        );
        let usage = measured.usage();
        assert_eq!(usage.answer_bytes, expected.len() as u64);
        measured.try_publish().unwrap();

        let exact = CompilerRequest::new(exact_profile(usage));
        assert_eq!(
            prepare_allowance_rejection(&exact, &withheld).unwrap(),
            expected
        );
        assert_eq!(exact.usage(), usage);
        exact.try_publish().unwrap();

        let one_under = CompilerRequest::new(exact_profile(CompilerUsage {
            answer_bytes: usage.answer_bytes - 1,
            ..usage
        }));
        let error = prepare_allowance_rejection(&one_under, &withheld).unwrap_err();
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert_eq!(one_under.try_publish(), Err(error));

        let cancelled = CompilerRequest::new(CompilerProfile::default());
        assert!(cancelled.cancel_handle().cancel());
        assert_eq!(
            prepare_allowance_rejection(&cancelled, &withheld),
            Err(CompilerError::Cancelled)
        );
        assert_eq!(cancelled.try_publish(), Err(CompilerError::Cancelled));
    }

    #[test]
    fn vm_compile_rejection_is_bounded_and_invalidates_on_display_panic() {
        let measured = CompilerRequest::new(CompilerProfile::default());
        assert_eq!(
            prepare_vm_compile_rejection(&measured, &"invalid bytecode").unwrap(),
            "error: invalid bytecode"
        );
        let usage = measured.usage();
        assert_eq!(usage.answer_bytes, 23);
        measured.try_publish().unwrap();

        let exact = CompilerRequest::new(exact_profile(usage));
        assert_eq!(
            prepare_vm_compile_rejection(&exact, &"invalid bytecode").unwrap(),
            "error: invalid bytecode"
        );
        assert_eq!(exact.usage(), usage);
        exact.try_publish().unwrap();

        let one_under = CompilerRequest::new(exact_profile(CompilerUsage {
            answer_bytes: usage.answer_bytes - 1,
            ..usage
        }));
        let error = prepare_vm_compile_rejection(&one_under, &"invalid bytecode").unwrap_err();
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert_eq!(one_under.try_publish(), Err(error));

        struct PanickingDisplay;
        impl std::fmt::Display for PanickingDisplay {
            fn fmt(&self, _: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                panic!("VM error display panicked")
            }
        }

        let panicked = CompilerRequest::new(CompilerProfile::default());
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = prepare_vm_compile_rejection(&panicked, &PanickingDisplay);
        }));
        assert!(result.is_err());
        assert_eq!(panicked.try_publish(), Err(CompilerError::Invalidated));
    }

    #[test]
    fn source_rendering_has_exact_storage_and_retirement_boundaries() {
        let repl = Repl::new();
        let items = ["fn helper() -> Int { 1 }".to_string()];
        let statements = ["let n = helper()".to_string(), "print(\"{n}\")".to_string()];
        let expected = "fn helper() -> Int { 1 }\n\nfn main() uses io {\n    let n = helper()\n    print(\"{n}\")\n}\n";

        let measured = CompilerRequest::new(CompilerProfile::default());
        let rendered = repl
            .render_with_request(&items, &statements, "uses io", &measured)
            .unwrap();
        assert_eq!(rendered, expected);
        let construction = measured.usage();
        retire_owned_text(measured.control(), rendered).unwrap();
        let complete = measured.usage();
        assert_eq!(complete.work, construction.work + 1);
        measured.try_publish().unwrap();

        let exact = CompilerRequest::new(exact_profile(complete));
        let actual = repl
            .render_with_request(&items, &statements, "uses io", &exact)
            .unwrap();
        assert_eq!(actual, expected);
        assert_eq!(exact.usage(), construction);
        retire_owned_text(exact.control(), actual).unwrap();
        assert_eq!(exact.usage(), complete);
        exact.try_publish().unwrap();

        let one_under = CompilerRequest::new(exact_profile(CompilerUsage {
            work: complete.work - 1,
            ..complete
        }));
        let rendered = repl
            .render_with_request(&items, &statements, "uses io", &one_under)
            .unwrap();
        assert_eq!(one_under.usage(), construction);
        let error = retire_owned_text(one_under.control(), rendered).unwrap_err();
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert_eq!(one_under.try_publish(), Err(error));

        let no_storage = CompilerRequest::new(exact_profile(CompilerUsage {
            storage: construction.storage - 1,
            ..complete
        }));
        let error = repl
            .render_with_request(&items, &statements, "uses io", &no_storage)
            .unwrap_err();
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert_eq!(no_storage.try_publish(), Err(error));

        let cancelled = CompilerRequest::new(CompilerProfile::default());
        assert!(cancelled.cancel_handle().cancel());
        assert_eq!(
            repl.render_with_request(&items, &statements, "uses io", &cancelled),
            Err(CompilerError::Cancelled)
        );
        assert_eq!(cancelled.try_publish(), Err(CompilerError::Cancelled));
    }

    fn repl_with_x() -> Repl {
        let mut repl = Repl::new();
        assert!(matches!(repl.feed("let x = 1").unwrap(), Answer::Quiet));
        repl
    }

    #[test]
    fn duplicate_name_spelling_retires_at_an_exact_boundary() {
        let measured = CompilerRequest::new(CompilerProfile::default());
        let taken = measured.format_temporary_text(format_args!("x")).unwrap();
        let construction = measured.usage();
        let mut report = Rejection::new("duplicate-binding", String::new(), Some(taken));
        report.retire_taken_with_request(&measured).unwrap();
        let complete = measured.usage();
        assert_eq!(complete.work, construction.work + 1);
        measured.try_publish().unwrap();

        let exact = CompilerRequest::new(exact_profile(complete));
        let taken = exact.format_temporary_text(format_args!("x")).unwrap();
        assert_eq!(exact.usage(), construction);
        let mut report = Rejection::new("duplicate-binding", String::new(), Some(taken));
        report.retire_taken_with_request(&exact).unwrap();
        assert_eq!(exact.usage(), complete);
        exact.try_publish().unwrap();

        let one_under = CompilerRequest::new(exact_profile(CompilerUsage {
            work: complete.work - 1,
            ..complete
        }));
        let taken = one_under.format_temporary_text(format_args!("x")).unwrap();
        assert_eq!(one_under.usage(), construction);
        let mut report = Rejection::new("duplicate-binding", String::new(), Some(taken));
        let error = report.retire_taken_with_request(&one_under).unwrap_err();
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert_eq!(one_under.try_publish(), Err(error));

        let cancelled = CompilerRequest::new(CompilerProfile::default());
        let taken = cancelled.format_temporary_text(format_args!("x")).unwrap();
        let at_cancel = cancelled.usage();
        let mut report = Rejection::new("duplicate-binding", String::new(), Some(taken));
        assert!(cancelled.cancel_handle().cancel());
        assert_eq!(
            report.retire_taken_with_request(&cancelled),
            Err(CompilerError::Cancelled)
        );
        assert_eq!(cancelled.usage(), at_cancel);
        assert_eq!(cancelled.try_publish(), Err(CompilerError::Cancelled));
    }

    #[test]
    fn duplicate_name_takeover_has_an_exact_and_rollback_boundary() {
        let measured = CompilerRequest::new(CompilerProfile::default());
        let mut measured_repl = repl_with_x();
        assert!(matches!(
            measured_repl
                .feed_with_request("let x = 2", &measured, &RootDatabase::default())
                .unwrap(),
            Answer::Quiet
        ));
        let complete = measured.usage();
        assert!(complete.answer_bytes > 0);

        let exact = CompilerRequest::new(exact_profile(complete));
        let mut exact_repl = repl_with_x();
        assert!(matches!(
            exact_repl
                .feed_with_request("let x = 2", &exact, &RootDatabase::default())
                .unwrap(),
            Answer::Quiet
        ));
        assert_eq!(exact.usage(), complete);

        let one_under = CompilerRequest::new(exact_profile(CompilerUsage {
            work: complete.work - 1,
            ..complete
        }));
        let mut refused_repl = repl_with_x();
        let items = refused_repl.items.clone();
        let statements = refused_repl.statements.clone();
        let clause = refused_repl.clause.clone();
        let values = refused_repl.values;
        let error = refused_repl
            .feed_with_request("let x = 2", &one_under, &RootDatabase::default())
            .err()
            .expect("one work unit below duplicate-name retirement");
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert_eq!(one_under.usage().work, complete.work - 1);
        assert_eq!(one_under.usage().answer_bytes, complete.answer_bytes);
        assert_eq!(refused_repl.items, items);
        assert_eq!(refused_repl.statements, statements);
        assert_eq!(refused_repl.clause, clause);
        assert_eq!(refused_repl.values, values);
        assert_eq!(one_under.try_publish(), Err(error));
    }

    fn syntax_rejection_module() -> ModuleData {
        project::analyze_source(
            "repl",
            "repl.wzi",
            "fn main() {\n    let =\n    let =\n}\n".to_string(),
        )
        .unwrap()
    }

    #[test]
    fn syntax_rejection_report_has_exact_and_one_under_boundaries() {
        let module = syntax_rejection_module();
        let expected_diagnostics = module.syntax_diagnostics();
        assert!(expected_diagnostics.len() > 1);

        let measured = CompilerRequest::new(CompilerProfile::default());
        let expected = render_repl_syntax_diagnostics(&measured, &module)
            .unwrap()
            .expect("syntax rejection");
        let complete = measured.usage();
        assert_eq!(
            expected
                .1
                .lines()
                .filter(|line| line.starts_with("error["))
                .count(),
            expected_diagnostics.len()
        );
        assert_eq!(complete.answer_bytes, expected.1.len() as u64);
        measured.try_publish().unwrap();

        let exact = CompilerRequest::new(exact_profile(complete));
        assert_eq!(
            render_repl_syntax_diagnostics(&exact, &module).unwrap(),
            Some(expected)
        );
        assert_eq!(exact.usage(), complete);
        exact.try_publish().unwrap();

        let one_under = CompilerRequest::new(exact_profile(CompilerUsage {
            work: complete.work - 1,
            ..complete
        }));
        let error = render_repl_syntax_diagnostics(&one_under, &module).unwrap_err();
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert_eq!(one_under.usage().work, complete.work - 1);
        assert_eq!(one_under.usage().answer_bytes, complete.answer_bytes);
        assert_eq!(one_under.try_publish(), Err(error));
    }

    #[test]
    fn diagnostic_report_invalidates_or_stops_after_source_preparation() {
        let module = syntax_rejection_module();
        let diagnostic =
            Diagnostic::error("repl-test", crate::span::Span::new(0, 2), "test diagnostic");

        let cancelled = CompilerRequest::new(CompilerProfile::default());
        let cancel = cancelled.cancel_handle();
        let mut pending = Some(&diagnostic);
        let diagnostics = std::iter::from_fn(|| {
            let diagnostic = pending.take()?;
            assert!(cancel.cancel());
            Some(diagnostic)
        });
        assert_eq!(
            render_repl_diagnostics(&cancelled, &module, diagnostics),
            Err(CompilerError::Cancelled)
        );
        assert!(cancelled.usage().storage > 0);
        assert_eq!(cancelled.try_publish(), Err(CompilerError::Cancelled));

        let panicked = CompilerRequest::new(CompilerProfile::default());
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let diagnostics = std::iter::once_with(|| -> &'static Diagnostic {
                panic!("diagnostic iterator panicked")
            });
            let _ = render_repl_diagnostics(&panicked, &module, diagnostics);
        }));
        assert!(result.is_err());
        assert!(panicked.usage().storage > 0);
        assert_eq!(panicked.try_publish(), Err(CompilerError::Invalidated));
    }

    #[test]
    fn source_fallback_has_answer_and_retirement_boundaries() {
        let mut repl = Repl::new();
        repl.statements.push("let =".to_string());
        let fallback = "fn main() {\n    let =\n}\n".to_string();
        assert!(
            project::analyze_source("repl", "repl.wzi", fallback.clone())
                .unwrap()
                .syntax_diagnostics()
                .len()
                > 1
        );

        let measured = CompilerRequest::new(CompilerProfile::default());
        assert_eq!(
            repl.source_with_request(&measured, &RootDatabase::default())
                .unwrap(),
            fallback
        );
        let complete = measured.usage();
        assert_eq!(complete.answer_bytes, fallback.len() as u64);
        measured.try_publish().unwrap();

        let exact = CompilerRequest::new(exact_profile(complete));
        assert_eq!(
            repl.source_with_request(&exact, &RootDatabase::default())
                .unwrap(),
            fallback
        );
        assert_eq!(exact.usage(), complete);
        exact.try_publish().unwrap();

        for limits in [
            CompilerUsage {
                work: complete.work - 1,
                ..complete
            },
            CompilerUsage {
                answer_bytes: complete.answer_bytes - 1,
                ..complete
            },
        ] {
            let one_under = CompilerRequest::new(exact_profile(limits));
            let error = repl
                .source_with_request(&one_under, &RootDatabase::default())
                .unwrap_err();
            assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
            assert!(one_under.usage().work <= limits.work);
            assert!(one_under.usage().answer_bytes <= limits.answer_bytes);
            assert_eq!(one_under.try_publish(), Err(error));
        }

        let cancelled = CompilerRequest::new(CompilerProfile::default());
        let db = RootDatabase::default();
        let prepared = repl
            .render_with_request(&repl.items, &repl.statements, &repl.clause, &cancelled)
            .unwrap();
        assert_eq!(prepared, fallback);
        let formatted = crate::fmt::format_with_request(&cancelled, &db, &prepared);
        assert!(matches!(
            &formatted,
            Err(crate::fmt::FormatError::Diagnostics(_))
        ));
        let at_cancel = cancelled.usage();
        assert!(cancelled.cancel_handle().cancel());
        assert_eq!(
            prepare_repl_source_answer(&cancelled, prepared, formatted),
            Err(CompilerError::Cancelled)
        );
        assert_eq!(cancelled.usage(), at_cancel);
        assert_eq!(cancelled.try_publish(), Err(CompilerError::Cancelled));
    }

    #[test]
    fn stopped_compilation_preserves_the_session_for_a_fresh_request() {
        let mut repl = Repl::new();
        assert!(matches!(
            repl.feed("fn saved() -> Int { 7 }").unwrap(),
            Answer::Quiet
        ));
        let items = repl.items.clone();
        let statements = repl.statements.clone();
        let clause = repl.clause.clone();
        let values = repl.values;
        let db = RootDatabase::default();
        for entry in ["fn stopped() {}", "let stopped = saved()", "saved()"] {
            let request = CompilerRequest::new(CompilerProfile::default());
            assert!(request.cancel_handle().cancel());
            assert!(matches!(
                repl.feed_with_request(entry, &request, &db),
                Err(CompilerError::Cancelled)
            ));
            assert_eq!(repl.items, items);
            assert_eq!(repl.statements, statements);
            assert_eq!(repl.clause, clause);
            assert_eq!(repl.values, values);
            assert!(repl.last_failure().is_none());
        }
        assert_eq!(printed(&mut repl, "saved()"), "7\n");
    }

    #[test]
    fn entry_profiles_refuse_then_allow_fresh_sessions_and_preserve_saved_locals() {
        let entries =
            include_str!("../tests/fixtures/embedded/templates/guest_depth_repl/session-01.wzi")
                .lines()
                .collect::<Vec<_>>();
        let profile = |max_call_depth| {
            crate::execution::ExecutionOptions { max_call_depth }
                .validate()
                .expect("supported profile")
        };
        let mut zero = Repl::with_profile(profile(0));
        assert!(matches!(zero.feed(entries[0]).unwrap(), Answer::Quiet));
        assert!(matches!(
            zero.feed(entries[1]).unwrap(),
            Answer::Panicked(_)
        ));
        let crate::execution::FailureCause::ResourceLimit(limit) =
            &zero.last_failure().expect("typed root refusal").cause
        else {
            panic!("expected a resource limit");
        };
        assert_eq!((limit.limit, limit.attempted), (0, 1));
        assert!(!zero.source().unwrap().contains("let saved"));

        let mut one = Repl::with_profile(profile(1));
        printed(&mut one, entries[0]);
        printed(&mut one, entries[1]);
        assert!(matches!(one.feed(entries[2]).unwrap(), Answer::Panicked(_)));
        let crate::execution::FailureCause::ResourceLimit(limit) =
            &one.last_failure().expect("typed callee refusal").cause
        else {
            panic!("expected a resource limit");
        };
        assert_eq!((limit.limit, limit.attempted), (1, 2));
        assert_eq!(limit.callee.name, "leaf");
        assert_eq!(printed(&mut one, entries[3]), "1\n");
        assert!(one.last_failure().is_none());

        let mut two = Repl::with_profile(profile(2));
        printed(&mut two, entries[0]);
        printed(&mut two, entries[1]);
        for _ in 0..3 {
            assert_eq!(printed(&mut two, entries[2]), "9\n");
        }
        assert_eq!(printed(&mut two, entries[3]), "1\n");
    }

    fn printed(repl: &mut Repl, entry: &str) -> String {
        match repl.feed(entry).unwrap() {
            Answer::Printed(text) => text,
            Answer::Quiet => String::new(),
            Answer::Rejected(report) => panic!("rejected `{entry}`:\n{report}"),
            Answer::Panicked(report) => panic!("panicked on `{entry}`:\n{report}"),
        }
    }

    fn rejected(repl: &mut Repl, entry: &str) -> String {
        match repl.feed(entry).unwrap() {
            Answer::Rejected(report) => report.text,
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

    fn panicked(repl: &mut Repl, entry: &str) -> String {
        match repl.feed(entry).unwrap() {
            Answer::Panicked(report) => report,
            _ => panic!("expected `{entry}` to panic"),
        }
    }

    /// A compile is one use of its database: the check reads the analyses
    /// `repl_modules` made, so every phase of the session's module and the
    /// prelude runs once, and the use leaves the database empty.
    #[test]
    fn a_compile_computes_each_phase_once_and_leaves_its_database_empty() {
        let repl = Repl::new();
        let db = RootDatabase::default();
        let request = CompilerRequest::new(CompilerProfile::default());
        assert!(repl.compile(&request, &db).is_ok());
        let counts = db.query_counts();
        assert_eq!(
            (counts.lex, counts.parse, counts.lower, counts.analyze),
            (2, 2, 2, 2)
        );
        let held = db.arena_counts();
        assert_eq!(
            (held.roots, held.sources, held.modules, held.cache_cells),
            (0, 0, 0, 0)
        );
    }

    fn run_both(source: String) -> (String, String) {
        let modules = project::with_prelude(vec![
            project::analyze_source("repl", "repl.wzi", source).unwrap(),
        ])
        .unwrap();
        let checked = project::check_modules(&modules, 0).unwrap();
        assert!(!checked.has_errors(), "the saved session must still check");
        let units: Vec<ModuleUnit> = modules.iter().map(|module| module.unit()).collect();

        let mut walked = Vec::new();
        crate::interp::run_main(&checked, &units, Vec::new(), 0, &mut walked)
            .expect("the tree-walker runs the saved session");
        let mut compiled = Vec::new();
        vm::run_main(&checked, &units, Vec::new(), 0, &mut compiled)
            .expect("the VM runs the saved session");
        (
            String::from_utf8(walked).expect("tree-walker output is UTF-8"),
            String::from_utf8(compiled).expect("VM output is UTF-8"),
        )
    }

    /// The flags `run` takes, applied to every entry: what `main` would
    /// then need is checked before the entry runs, and a refused entry
    /// leaves the session as it was.
    #[test]
    fn a_session_is_attenuated_like_a_launch() {
        let mut repl = Repl::with_grants(&[], true).expect("nothing to grant is a grant");
        printed(&mut repl, "let x = 1 + 1");
        let why = rejected(&mut repl, "print(\"{x}\")");
        assert!(why.contains("uses io"), "{why}");
        assert!(why.contains("--allow io"), "{why}");
        assert!(
            !repl.source().unwrap().contains("print"),
            "{}",
            repl.source().unwrap()
        );

        let mut repl = Repl::with_grants(&["io".to_string()], false).expect("io is an effect");
        printed(&mut repl, "let x = 1 + 1");
        assert_eq!(printed(&mut repl, "print(\"{x}\")"), "2\n");

        assert!(matches!(
            Repl::with_grants(&["nonsense".to_string()], false),
            Err(ReplError::Allowance(AllowanceError::Unknown(name))) if name == "nonsense"
        ));
    }

    #[test]
    fn a_multi_line_entry_is_canonically_indented() {
        // The session accumulates entries as they were typed, at one level of
        // indentation each; what a saved file needs is the formatter's answer.
        let mut repl = Repl::new();
        printed(&mut repl, "let xs = [1, 2, 3]");
        printed(&mut repl, "for x in xs {\n    print(\"{x}\")\n}");
        let source = repl.source().unwrap();
        assert_eq!(
            source,
            "fn main() uses io {\n    let xs = [1, 2, 3]\n    for x in xs {\n        print(\"{x}\")\n    }\n}\n"
        );
        assert_eq!(crate::fmt::format(&source).as_deref(), Ok(source.as_str()));
    }

    #[test]
    fn a_binding_outlives_the_entry_that_made_it() {
        let mut repl = Repl::new();
        assert_eq!(printed(&mut repl, "let n = 21"), "");
        assert_eq!(printed(&mut repl, "n * 2"), "42\n");
        assert_eq!(printed(&mut repl, "n"), "21\n");
    }

    #[test]
    fn a_later_nonescaping_closure_shares_an_existing_local() {
        let mut repl = Repl::new();
        assert_eq!(printed(&mut repl, "let n = 21"), "");
        assert_eq!(printed(&mut repl, "[0].map(fn(_item) { n })"), "[21]\n");

        let expected = "[21]\n";
        let (walked, compiled) = run_both(repl.source().unwrap());
        assert_eq!(walked, expected);
        assert_eq!(compiled, expected);
    }

    #[test]
    fn nested_nonescaping_closures_share_a_resumed_local() {
        let mut repl = Repl::new();
        assert_eq!(printed(&mut repl, "let base = 40"), "");
        assert_eq!(
            printed(
                &mut repl,
                "[0].map(fn(_outer) { [0].map(fn(_inner) { base + 2 })[0] })",
            ),
            "[42]\n"
        );

        let expected = "[42]\n";
        let (walked, compiled) = run_both(repl.source().unwrap());
        assert_eq!(walked, expected);
        assert_eq!(compiled, expected);
    }

    #[test]
    fn a_panicking_entry_cannot_mutate_a_resumed_cell() {
        let mut repl = Repl::new();
        printed(&mut repl, "var total = 7");
        assert_eq!(
            printed(
                &mut repl,
                "[0].map(fn(_item) {\n    total += 1\n    total\n})",
            ),
            "[8]\n"
        );
        match repl
            .feed("let doomed = {\n    total += 10\n    1 / 0\n}")
            .unwrap()
        {
            Answer::Panicked(report) => assert!(report.contains("division by zero"), "{report}"),
            _ => panic!("expected the later entry to panic"),
        }
        assert_eq!(printed(&mut repl, "total"), "8\n");
    }

    #[test]
    fn identity_values_keep_their_identity_across_entries() {
        let mut repl = Repl::new();
        printed(&mut repl, "let ch: Channel<Int> = channel(2)");
        printed(&mut repl, "ch.send(7)");
        assert_eq!(printed(&mut repl, "ch.receive()"), "Some(7)\n");
    }

    #[test]
    fn incompatible_retained_declarations_reject_items_before_publication() {
        let mut repl = Repl::new();
        printed(&mut repl, "let n = 41");
        printed(&mut repl, "let f = fn() -> Int { n + 1 }");
        let before = repl.source().unwrap();
        let declaration = repl
            .closure_declarations
            .iter_mut()
            .find(|declaration| !declaration.captures.is_empty())
            .unwrap();
        declaration.captures.push(declaration.captures[0]);
        let report = rejected(&mut repl, "fn dummy() -> Int { 0 }");
        assert!(
            report.contains("retained closure's declaration changed"),
            "{report}"
        );
        assert_eq!(repl.source().unwrap(), before);
        assert_eq!(
            repl.closure_declarations
                .iter()
                .map(|declaration| declaration.captures.len())
                .max(),
            Some(2)
        );
    }

    #[test]
    fn closure_declaration_preparation_has_exact_and_abnormal_boundaries() {
        let empty = CompilerRequest::new(CompilerProfile::default());
        assert!(
            prepare_closure_declarations(&empty, &[], &crate::vm::Program::default())
                .ok()
                .expect("empty registry")
                .is_empty()
        );
        assert_eq!(empty.usage().work, 3);
        let mut repl = Repl::new();
        printed(&mut repl, "let n = 41");
        printed(&mut repl, "let f = fn() -> Int { n + 1 }");
        let built = repl
            .compile(
                &CompilerRequest::new(CompilerProfile::default()),
                &RootDatabase::default(),
            )
            .ok()
            .expect("prepared declaration fixture");
        let measured = CompilerRequest::new(CompilerProfile::default());
        let declarations =
            prepare_closure_declarations(&measured, &repl.closure_declarations, &built.program)
                .ok()
                .expect("prepared declaration fixture");
        assert_eq!(declarations.len(), repl.closure_declarations.len());
        let usage = measured.usage();
        let exact = CompilerRequest::new(exact_profile(usage));
        prepare_closure_declarations(&exact, &repl.closure_declarations, &built.program)
            .ok()
            .expect("prepared declaration fixture");
        assert_eq!(exact.usage(), usage);
        exact.try_publish().expect("prepared declaration fixture");
        for limits in [
            CompilerUsage {
                work: usage.work - 1,
                ..usage
            },
            CompilerUsage {
                storage: usage.storage - 1,
                ..usage
            },
        ] {
            let stopped = CompilerRequest::new(exact_profile(limits));
            let error =
                prepare_closure_declarations(&stopped, &repl.closure_declarations, &built.program)
                    .unwrap_err();
            assert!(matches!(
                error,
                CompileError::Compiler(CompilerError::BudgetExceeded { .. })
            ));
        }
        let cancelled = CompilerRequest::new(CompilerProfile::default());
        cancelled.cancel_handle().cancel();
        assert!(matches!(
            prepare_closure_declarations(&cancelled, &repl.closure_declarations, &built.program),
            Err(CompileError::Compiler(CompilerError::Cancelled))
        ));
        assert_eq!(printed(&mut repl, "f()"), "42\n");
    }

    #[test]
    fn an_item_publishes_its_closure_declarations() {
        let mut repl = Repl::new();
        printed(
            &mut repl,
            "fn make() -> fn(Int) -> Int { fn(value: Int) -> Int { value + 1 } }",
        );
        assert_eq!(repl.closure_declarations.len(), 1);
        printed(&mut repl, "let saved = make()");
        assert_eq!(printed(&mut repl, "saved(41)"), "42\n");
    }

    #[test]
    fn failed_evaluation_preserves_the_retained_declaration_baseline() {
        let mut repl = Repl::new();
        printed(&mut repl, "let n = 41");
        printed(&mut repl, "let f = fn() -> Int { n + 1 }");
        let before: Vec<_> = repl
            .closure_declarations
            .iter()
            .map(|declaration| {
                (
                    declaration.site,
                    declaration.params.clone(),
                    declaration.captures.clone(),
                )
            })
            .collect();
        panicked(
            &mut repl,
            "let doomed = {\nlet candidate = fn() -> Int { n }\nlet value = candidate()\nvalue / 0\n}",
        );
        let after: Vec<_> = repl
            .closure_declarations
            .iter()
            .map(|declaration| {
                (
                    declaration.site,
                    declaration.params.clone(),
                    declaration.captures.clone(),
                )
            })
            .collect();
        assert_eq!(after, before);
        printed(&mut repl, "fn dummy() -> Int { 0 }");
        assert_eq!(printed(&mut repl, "f()"), "42\n");
    }

    #[test]
    fn a_stored_closure_survives_a_later_item() {
        let mut repl = Repl::new();
        printed(&mut repl, "let f = fn(x: Int) -> Int { x + 1 }");
        printed(&mut repl, "fn dummy() -> Int { 0 }");
        assert_eq!(printed(&mut repl, "f(41)"), "42\n");

        let (walked, compiled) = run_both(repl.source().unwrap());
        assert_eq!(walked, "42\n");
        assert_eq!(compiled, "42\n");
    }

    #[test]
    fn a_stored_main_function_does_not_retarget_to_a_later_item() {
        let mut repl = recursive_repl();
        printed(&mut repl, "let saved = main");
        printed(&mut repl, "fn dummy() { panic(\"retargeted\") }");
        let report = panicked(&mut repl, "saved()");
        assert!(!report.contains("retargeted"), "{report}");
        assert_recursion_limit(&repl, &report);
    }

    #[test]
    fn nested_stored_main_functions_keep_their_source_identity() {
        let mut repl = recursive_repl();
        printed(&mut repl, "let saved = [main]");
        printed(&mut repl, "let invoke = fn() { saved[0]() }");
        printed(&mut repl, "fn dummy() { panic(\"retargeted\") }");
        let report = panicked(&mut repl, "invoke()");
        assert!(!report.contains("retargeted"), "{report}");
        assert_recursion_limit(&repl, &report);
    }

    #[test]
    fn a_rejected_item_does_not_rekey_a_stored_main_function() {
        let mut repl = recursive_repl();
        printed(&mut repl, "let saved = main");
        let report = rejected(&mut repl, "fn broken() { nowhere }");
        assert!(report.contains("unknown-name"), "{report}");
        printed(&mut repl, "fn dummy() { panic(\"retargeted\") }");
        let report = panicked(&mut repl, "saved()");
        assert!(!report.contains("retargeted"), "{report}");
        assert_recursion_limit(&repl, &report);
    }

    fn recursive_repl() -> Repl {
        Repl::with_profile(
            crate::execution::ExecutionOptions {
                max_call_depth: 4000,
            }
            .validate()
            .expect("supported profile"),
        )
    }

    fn assert_recursion_limit(repl: &Repl, report: &str) {
        let crate::execution::FailureCause::ResourceLimit(limit) =
            &repl.last_failure().expect("typed recursion refusal").cause
        else {
            panic!("expected a resource limit");
        };
        assert_eq!((limit.limit, limit.attempted), (4000, 4001));
        assert_eq!(
            report.lines().next(),
            Some("resource limit reached: guest-call-depth (limit 4000, attempted 4001)")
        );
    }

    #[test]
    fn multiple_stored_closures_keep_distinct_sites() {
        let mut repl = Repl::new();
        printed(&mut repl, "let inc = fn(x: Int) -> Int { x + 1 }");
        printed(&mut repl, "let double = fn(x: Int) -> Int { x * 2 }");
        printed(&mut repl, "fn dummy() -> Int { 0 }");
        assert_eq!(printed(&mut repl, "inc(20) + double(10)"), "41\n");
    }

    #[test]
    fn nested_closures_survive_an_item_with_a_default_body() {
        let mut repl = Repl::new();
        printed(
            &mut repl,
            "let make = fn(offset: Int) -> fn(Int) -> Int {\n    fn(value: Int) -> Int { value + offset }\n}",
        );
        printed(&mut repl, "let add_two = make(2)");
        printed(&mut repl, "fn dummy(value: Int = 0) -> Int { value }");
        assert_eq!(printed(&mut repl, "dummy()"), "0\n");
        assert_eq!(printed(&mut repl, "add_two(40)"), "42\n");

        let (walked, compiled) = run_both(repl.source().unwrap());
        assert_eq!(walked, "0\n42\n");
        assert_eq!(compiled, "0\n42\n");
    }

    #[test]
    fn a_rejected_entry_does_not_rekey_a_stored_closure() {
        let mut repl = Repl::new();
        printed(&mut repl, "let f = fn(x: Int) -> Int { x + 1 }");
        let report = rejected(&mut repl, "fn broken() -> Int { nowhere }");
        assert!(report.contains("unknown-name"), "{report}");
        assert_eq!(printed(&mut repl, "f(41)"), "42\n");
    }

    #[test]
    fn renaming_an_item_does_not_rekey_a_closure_it_created() {
        let mut repl = Repl::new();
        printed(&mut repl, "fn make() -> fn() -> Int { fn() -> Int { 1 } }");
        printed(&mut repl, "let old = make()");
        printed(&mut repl, "fn make() -> fn() -> Int { fn() -> Int { 2 } }");
        assert_eq!(printed(&mut repl, "old()"), "1\n");
        assert_eq!(printed(&mut repl, "make()()"), "2\n");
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
    fn only_the_generated_main_borrows_effect_inference() {
        let mut repl = Repl::new();
        let report = rejected(&mut repl, "fn noisy() { print(\"noise\") }");
        assert!(report.contains("error[missing-effect]"), "{report}");
        assert!(report.contains("`noisy`"), "{report}");
        assert!(
            !repl.source().unwrap().contains("noisy"),
            "{}",
            repl.source().unwrap()
        );

        printed(&mut repl, "fn noisy() uses io { print(\"noise\") }");
        assert_eq!(printed(&mut repl, "noisy()"), "noise\n");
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
    fn a_return_would_end_a_session_that_keeps_going() {
        let mut repl = Repl::new();
        printed(&mut repl, "let n = 1");
        for entry in [
            "return",
            "return 5",
            "for i in 0..2 {\n    return\n}",
            "if { return } {}",
            "while ({ return }) {}",
            "assert { return }",
            "print({ return })",
            "let x = [{ return }]",
            "let x = \"{return 1}\"",
        ] {
            let report = rejected(&mut repl, entry);
            assert!(
                report.contains("would end the session"),
                "{entry}: {report}"
            );
        }
        // A closure's `return` is a different body, and is fine.
        printed(&mut repl, "let f = fn() -> Int { return 3 }");
        assert_eq!(printed(&mut repl, "f()"), "3\n");
        assert_eq!(printed(&mut repl, "n"), "1\n");
    }

    #[test]
    fn a_spawned_return_finishes_its_task_and_an_outer_return_still_ends_the_session() {
        let mut repl = Repl::new();
        printed(&mut repl, "let n = 1");
        assert_eq!(
            printed(
                &mut repl,
                "scope {\n    let task = spawn { return 3 }\n    task.join()\n}",
            ),
            "3\n"
        );
        assert_eq!(
            printed(
                &mut repl,
                "scope {\n    let _ = spawn { return 5 }\n    9\n}",
            ),
            "9\n"
        );
        let report = rejected(
            &mut repl,
            "scope {\n    let task = spawn { return 3 }\n    return task.join()\n}",
        );
        assert!(report.contains("would end the session"), "{report}");
        assert_eq!(printed(&mut repl, "n"), "1\n");
    }

    #[test]
    fn a_failed_spawned_task_rolls_back_the_entry_and_the_session_can_continue() {
        let mut repl = Repl::new();
        printed(&mut repl, "var total = 7");
        printed(
            &mut repl,
            "fn fail_task() -> Int { panic(\"child failed\") }",
        );
        let report = panicked(
            &mut repl,
            "scope {\n    total = 8\n    let task = spawn fail_task()\n    let _ = task.join()\n}",
        );
        assert!(report.contains("child failed"), "{report}");
        assert_eq!(printed(&mut repl, "total"), "7\n");
        assert_eq!(
            printed(
                &mut repl,
                "scope {\n    let task = spawn { return 4 }\n    task.join()\n}",
            ),
            "4\n"
        );
    }

    #[test]
    fn return_discovery_fits_an_ordinary_stack_and_respects_body_boundaries() {
        std::thread::spawn(|| {
            use crate::ast::{Block, Expr, ExprId, ExprKind, Item};
            use crate::span::Span;

            let source =
                project::analyze_source("main", "main.wzi", "fn main() {}".into()).unwrap();
            let mut module = source.ast().clone();
            let leaf = ExprId(module.exprs.len() as u32);
            module.exprs.push(Expr {
                kind: ExprKind::Return(None),
                span: Span::new(0, 0),
            });
            let mut body = leaf;
            for _ in 0..20_000 {
                let next = ExprId(module.exprs.len() as u32);
                module.exprs.push(Expr {
                    kind: ExprKind::Block(Block {
                        stmts: Vec::new(),
                        tail: Some(body),
                    }),
                    span: Span::new(0, 0),
                });
                body = next;
            }
            let Item::Fn(main) = &mut module.items[0] else {
                panic!("main function")
            };
            main.body = body;
            assert!(returns_from_main(&module));
            module.exprs[leaf.0 as usize].kind = ExprKind::Int(crate::numeric::Exact::from_i64(0));
            assert!(!returns_from_main(&module));

            for source in [
                "fn helper() { return }\nfn main() {}",
                "fn main() { let f = fn() { return } }",
            ] {
                assert!(!returns_from_main(
                    project::analyze_source("main", "main.wzi", source.into())
                        .unwrap()
                        .ast()
                ));
            }
        })
        .join()
        .expect("return discovery uses a heap worklist");
    }

    #[test]
    fn a_panicking_entry_rolls_the_session_back() {
        let mut repl = Repl::new();
        printed(&mut repl, "var total = 7");
        match repl.feed("1 / 0").unwrap() {
            Answer::Panicked(report) => assert!(report.contains("division by zero"), "{report}"),
            _ => panic!("expected a panic"),
        }
        assert_eq!(printed(&mut repl, "total"), "7\n");
    }

    #[test]
    fn a_failed_sort_by_key_leaves_the_list_in_its_original_order() {
        let mut repl = Repl::new();
        printed(&mut repl, "var values = [3, 1, 2]");
        let report = panicked(
            &mut repl,
            "values.sort_by_key(fn(value) { if value == 1 { panic(\"stop\") } else { value } })",
        );
        assert!(report.contains("stop"), "{report}");
        assert_eq!(printed(&mut repl, "values"), "[3, 1, 2]\n");
    }

    /// Each entry is a declaration, not a statement inside `main`, and the
    /// conformance's function is called like any other.
    #[test]
    fn an_interface_and_a_conformance_entry_join_the_session() {
        let mut repl = Repl::new();
        printed(&mut repl, "struct Point {\n    x: Int\n}");
        printed(&mut repl, "let p = Point(x: 1)");
        printed(
            &mut repl,
            "interface Measure {\n    fn measure(value: Self) -> Int\n}",
        );
        printed(
            &mut repl,
            "conform Point to Measure {\n    fn measure(point: Point) -> Int {\n        point.x * 10\n    }\n}",
        );
        let source = repl.source().unwrap();
        assert!(source.contains("interface Measure"), "{source}");
        assert!(source.contains("conform Point to Measure"), "{source}");
        assert_eq!(printed(&mut repl, "p.measure()"), "10\n");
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
        let source = repl.source().unwrap();
        assert!(source.contains("fn twice(x: Int) -> Int"));
        assert!(source.contains("let n = 21"));
        assert!(source.contains("fn main()"));
        // And it is a real program: checking it says nothing.
        let modules = crate::project::with_prelude(vec![
            crate::project::analyze_source("s", "s.wzi", source).unwrap(),
        ])
        .unwrap();
        let checked = crate::project::check_modules(&modules, 0).unwrap();
        assert!(!checked.has_errors());
    }

    #[test]
    fn a_block_takes_as_many_lines_as_it_takes() {
        assert!(incomplete("for i in 1..=3 {").unwrap());
        assert!(incomplete("fn f() {\n    1").unwrap());
        assert!(!incomplete("fn f() {\n    1\n}").unwrap());
        assert!(!incomplete("let n = 1").unwrap());
        // A brace inside a string is text, not structure.
        assert!(!incomplete("print(\"{n}\")").unwrap());
        assert!(incomplete("let text = \"\"\"").unwrap());
        assert!(incomplete("let text = \"\"\"\nbody").unwrap());
        assert!(!incomplete("let text = \"\"\"\nbody\n\"\"\"").unwrap());
    }

    #[test]
    fn a_value_with_no_text_form_is_still_bound() {
        let mut repl = Repl::new();
        printed(&mut repl, "let f = fn(x: Int) -> Int { x }");
        // A closure has no `Show`, so there is nothing to print, but the
        // binding is worth keeping.
        assert_eq!(printed(&mut repl, "f(41) + 1"), "42\n");
    }

    #[test]
    fn a_name_written_again_takes_over() {
        let mut repl = Repl::new();
        printed(&mut repl, "let x = 1");
        assert_eq!(printed(&mut repl, "x"), "1\n");
        printed(&mut repl, "let x = 2");
        assert_eq!(printed(&mut repl, "x"), "2\n");
        // Including at a different type, which is what a prompt is for.
        printed(&mut repl, "let x = \"third\"");
        assert_eq!(printed(&mut repl, "x"), "third\n");
    }

    #[test]
    fn a_declaration_written_again_takes_over_too() {
        let mut repl = Repl::new();
        printed(&mut repl, "fn f() -> Int {\n    1\n}");
        assert_eq!(printed(&mut repl, "f()"), "1\n");
        printed(&mut repl, "fn f() -> Int {\n    2\n}");
        assert_eq!(printed(&mut repl, "f()"), "2\n");

        printed(&mut repl, "struct P {\n    a: Int\n}");
        printed(&mut repl, "let p = P(a: 1)");
        printed(&mut repl, "struct P {\n    a: String\n}");
        printed(&mut repl, "let p = P(a: \"hi\")");
        assert_eq!(printed(&mut repl, "p.a"), "hi\n");
    }

    /// What held the name keeps its value, so the statements that ran against
    /// it still do, which is what makes `:source` a file that does what the
    /// session did.
    #[test]
    fn what_held_the_name_keeps_its_value() {
        let mut repl = Repl::new();
        printed(&mut repl, "let x = 1");
        assert_eq!(printed(&mut repl, "print(\"first {x}\")"), "first 1\n");
        printed(&mut repl, "let x = 2");
        assert_eq!(printed(&mut repl, "x"), "2\n");

        let source = repl.source().unwrap();
        assert!(source.contains("let x1 = 1"), "{source}");
        assert!(source.contains("print(\"first {x1}\")"), "{source}");
        assert!(source.contains("let x = 2"), "{source}");
        let modules = crate::project::with_prelude(vec![
            crate::project::analyze_source("s", "s.wzi", source).unwrap(),
        ])
        .unwrap();
        let checked = crate::project::check_modules(&modules, 0).unwrap();
        assert!(!checked.has_errors());
    }

    /// Over tokens, not over text: the word inside a string is prose, and the
    /// one inside an interpolation hole is a name.
    #[test]
    fn taking_a_name_over_does_not_reach_into_a_string() {
        let mut repl = Repl::new();
        printed(&mut repl, "let x = 1");
        printed(&mut repl, "print(\"the letter x is {x}\")");
        printed(&mut repl, "let x = 2");
        let source = repl.source().unwrap();
        assert!(source.contains("\"the letter x is {x1}\""), "{source}");
    }

    /// A rename that does not make the session compile is not an answer: the
    /// refusal the entry actually earned stands.
    #[test]
    fn an_entry_that_is_wrong_for_another_reason_is_still_refused() {
        let mut repl = Repl::new();
        printed(&mut repl, "let x = 1");
        let report = rejected(&mut repl, "let x = nowhere()");
        assert!(report.contains("unknown-name"), "{report}");
        assert_eq!(printed(&mut repl, "x"), "1\n");
    }

    /// The session decides where an entry ends, and the language decides where
    /// a line does. `incomplete` used to answer with bracket depth alone,
    /// which is one of the four rules spec/01 states.
    #[test]
    fn an_entry_ends_where_the_language_says_a_line_does() {
        // Rule 1, as before.
        assert!(incomplete("for i in 1..=3 {").unwrap());
        assert!(!incomplete("let n = 1").unwrap());
        // Rule 2: a line ending on something that continues it.
        assert!(incomplete("let x = 1 +").unwrap());
        assert!(incomplete("let xs = [").unwrap());
        assert!(incomplete("let x =").unwrap());
        assert!(incomplete("f(a,").unwrap());
        assert!(incomplete("let x = value.").unwrap());
        assert!(incomplete("let x = value?.").unwrap());
        // Rule 4, and the body every declaration needs.
        assert!(incomplete("fn f()").unwrap());
        assert!(incomplete("interface Describe").unwrap());
        assert!(incomplete("conform Point to Describe").unwrap());
        assert!(incomplete("fn f()\n    -> Int").unwrap());
        assert!(!incomplete("fn f() -> Int {\n    1\n}").unwrap());
        assert!(
            !incomplete("interface Describe {\n    fn describe(value: Self) -> String\n}").unwrap()
        );
        assert!(incomplete("struct P {").unwrap());
        // A brace inside a string is text, not structure.
        assert!(!incomplete("print(\"{n}\")").unwrap());
    }

    #[test]
    fn a_wrapped_line_is_read_to_its_end() {
        let mut repl = Repl::new();
        printed(&mut repl, "let x = 1 +\n    2");
        assert_eq!(printed(&mut repl, "x"), "3\n");
        printed(
            &mut repl,
            "let text = \" hello \".\n    trim().\n    to_upper()",
        );
        assert_eq!(printed(&mut repl, "text"), "HELLO\n");
        printed(&mut repl, "fn f()\n    -> Int\n{\n    2\n}");
        assert_eq!(printed(&mut repl, "f()"), "2\n");
    }

    #[test]
    fn a_leading_chain_cannot_rewrite_an_entry_that_ran() {
        let mut repl = Repl::new();
        printed(&mut repl, "let s = \"hello\"");
        printed(&mut repl, "let t = s");
        let report = rejected(&mut repl, "    .to_upper()");
        assert!(
            report.contains("end the previous line with the operator"),
            "{report}"
        );
        assert_eq!(printed(&mut repl, "t"), "hello\n");
        assert!(
            repl.source().unwrap().contains("let t = s\n"),
            "{}",
            repl.source().unwrap()
        );

        // A binary operator leads a line the same way ([ADR-0096]), and a
        // flush `-` is negation, so it opens an entry rather than continuing
        // one.
        let mut numbers = Repl::new();
        printed(&mut numbers, "let n = 5");
        assert!(rejected(&mut numbers, "    && true").contains("continues the entry before it"));
        assert_eq!(printed(&mut numbers, "-n"), "-5\n");
    }

    /// A generic function's closure has a body for each plan; the session keeps
    /// both declarations and compares each against its own counterpart.
    #[test]
    fn a_generic_closure_keeps_both_plans_across_entries() {
        let mut repl = Repl::new();
        let feed = |repl: &mut Repl, lines: &[&str]| {
            repl.feed(&lines.join(
                "
",
            ))
            .unwrap()
        };
        let apply = [
            "fn apply<T>(x: T) -> T {",
            "let g = fn(y: T) -> T { y }",
            "g(x)",
            "}",
        ];
        match feed(&mut repl, &apply) {
            Answer::Quiet => {}
            Answer::Rejected(report) => panic!("{}", report.text),
            _ => panic!("a declaration answers nothing"),
        }
        let printed = |answer: Answer| match answer {
            Answer::Printed(text) => text,
            Answer::Rejected(report) => panic!("{}", report.text),
            Answer::Panicked(text) => panic!("{text}"),
            Answer::Quiet => panic!("nothing printed"),
        };
        assert_eq!(printed(feed(&mut repl, &["print(\"{apply(1)}\")"])), "1\n");
        assert!(matches!(feed(&mut repl, &["let b = 2"]), Answer::Quiet));
        assert_eq!(printed(feed(&mut repl, &["print(\"{apply(b)}\")"])), "2\n");
        let redefined = [
            "fn apply<T>(x: T) -> T {",
            "let h = fn(y: T) -> T { y }",
            "h(x)",
            "}",
        ];
        match feed(&mut repl, &redefined) {
            Answer::Rejected(report) => panic!("{}", report.text),
            Answer::Panicked(text) => panic!("{text}"),
            Answer::Quiet | Answer::Printed(_) => {}
        }
        assert_eq!(printed(feed(&mut repl, &["print(\"{b}\")"])), "2\n");
    }
}
