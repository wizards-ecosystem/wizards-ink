//! `wzi repl`: each entry joins one accumulating source, is checked whole, and only its new code runs.
//! A name written again takes over; what held it is renamed, so `:source` still does what ran.

use crate::authority::CheckedLaunch;
use std::cell::RefCell;
use std::fmt;
use std::io::Write;

use crate::RootDatabase;
use crate::api::{RenameError, RetireWithRequest, Session, WorkspaceChange};
use crate::authority::{Allowance, AllowanceError, AuditReport, Withheld};
use crate::check::world::ValueDef;
use crate::check::{Binding, Checked, PreparedTemporaryChecked};
use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::{
    PrepaidTextBuffer, RetirementPermit, finish_owned, reserve_vec, retire_owned_text, retire_text,
    text_eq, u64_len,
};
use crate::compiler_control::{CompilerError, CompilerProfile, CompilerRequest, CompilerUsage};
use crate::db::SourceFile;
use crate::diagnostics::{Diagnostic, Severity, TextEdit};
use crate::interp::{ModuleUnit, render_panic};
use crate::project::{self, ModuleData};
use crate::syntax::token::{Token, TokenKind};
use crate::vm;
use wizexec::authority::{AuditDriver, AuditLog, Launch};
use wizexec::execution::ExecutionProfile;
use wizexec::interp::{ExecutionError, Panic};
use wizir::code::Body as CompiledBody;
use wizir::code::Program;
use wizir::ids::FnId;
use wizir::span::Span;
use wizvm::MainState;

/// One accumulating program, plus the machine state its statements have built.
pub struct Repl {
    items: Vec<String>,
    /// Statements inside `fn main()`.
    statements: Vec<String>,
    state: MainState,
    closure_declarations: Vec<RetainedClosureDeclaration>,
    /// Each candidate is first checked without this clause to infer it, then compiled with it.
    clause: String,
    /// One seed per session, so a session drawing from `std.random` replays the same way.
    seed: u64,
    /// The narrowing at launch `wzi run` applies to `main`, applied to every entry.
    allowance: Allowance,
    profile: ExecutionProfile,
    last_failure: Option<Panic>,
    audit: Option<AuditLog>,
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
            clause: String::new(),
            seed: wizexec::runtime::fresh_seed(),
            allowance: Allowance::default(),
            profile,
            last_failure: None,
            audit: None,
        }
    }

    /// Records every admission of the session, for `audit_report` at its end.
    #[must_use]
    pub fn audited(mut self) -> Self {
        self.audit = Some(AuditLog::new(
            self.allowance.mode(),
            &[] as &[crate::interp::ModuleUnit<'_>],
        ));
        self
    }

    /// The session's report: its events so far beside the manifest of the program it has built.
    pub fn audit_report(&mut self) -> Result<Option<AuditReport>, CompilerError> {
        if self.audit.is_none() {
            return Ok(None);
        }
        let source = self.source()?;
        let module = crate::project::analyze_source("main", "main.wzi", source)?;
        let session = crate::api::Session::from_modules(vec![module], 0)?;
        let manifest = crate::authority::manifest(&session)?;
        Ok(self.audit.take().map(|log| log.report(manifest)))
    }

    /// A session that may do only what `--allow` granted; the empty session knows every effect and reaches no binding.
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
        let world = &built.checked.world;
        let (_, unmatched) = repl.allowance.native_grants(world, &[], std::iter::empty());
        if !unmatched.is_empty() {
            let withheld = Withheld {
                unmatched,
                ..Withheld::default()
            };
            return Err(ReplError::Rejected(Rejection::bare(
                withheld.explain("the session", "uses"),
            )));
        }
        Ok(repl)
    }

    pub fn allowance(&self) -> &Allowance {
        &self.allowance
    }

    /// Whether the session's allowance covers `effect`, resolved in the world of the program built so far.
    pub fn permits(&self, effect: &str) -> Result<bool, ReplError> {
        let request = CompilerRequest::new(CompilerProfile::default());
        let built = self.compile(&request, &RootDatabase::default())?;
        request.try_publish().map_err(ReplError::Compiler)?;
        Ok(self.allowance.permits(&built.checked.world, effect))
    }

    pub fn last_failure(&self) -> Option<&Panic> {
        self.last_failure.as_ref()
    }

    /// One entry is one line, or a block that took several.
    pub fn feed(&mut self, entry: &str) -> Result<Answer, CompilerError> {
        let request = CompilerRequest::new(CompilerProfile::default());
        let db = RootDatabase::default();
        self.feed_with_request(entry, &request, &db)
    }

    /// The session as one canonically formatted file; only the formatter can place a multi-line entry.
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
        let previous_failure = self.last_failure.take();
        // Every attempt an entry makes is a speculation: the answer limits are charged once, for the answer given.
        let candidate = request
            .control()
            .speculate(|| self.feed_candidate(entry, request, db));
        let result = candidate.and_then(|answer| match answer {
            EntryAnswer::Prepared(answer) => {
                if let Answer::Rejected(rejection) = &answer {
                    request.control().charge(CompilerUsage {
                        diagnostics: rejection.diagnostics,
                        answer_bytes: u64_len(request.control(), rejection.text.len())?,
                        ..CompilerUsage::default()
                    })?;
                }
                request.try_publish()?;
                Ok(answer)
            }
            EntryAnswer::Published(answer) => Ok(answer),
        });
        if result.is_err() {
            self.last_failure = previous_failure;
        }
        result
    }

    fn source_with_request(
        &self,
        request: &CompilerRequest,
        db: &RootDatabase,
    ) -> Result<String, CompilerError> {
        let text = Self::render_with_request(&self.items, &self.statements, &self.clause, request)?;
        let formatted = crate::fmt::format_file_with_request(
            request,
            db,
            "<format>",
            &text,
            crate::level::Level::CURRENT,
        );
        prepare_repl_source_answer(request, text, formatted)
    }

    /// A compile as one use of `db`, so the check reads the analyses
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
        // The compiler's `unused-result` complaint marks an expression, whose value gets shown.
        match self.run_statements(&[entry.to_string()], request, db)? {
            EntryAnswer::Prepared(Answer::Rejected(rejection))
                if rejection.code == Some("unused-result") =>
            {
                let name = self.fresh_name("_result", request, db)?;
                let bind = format!("let {name} = {entry}");
                let show = format!("print(\"{{{name}}}\")");
                retire_owned_text(request.control(), name)?;
                match self.run_statements(&[bind.clone(), show], request, db)? {
                    // No text form: keep the binding and say nothing.
                    EntryAnswer::Prepared(Answer::Rejected(_)) => {
                        self.run_statements(&[bind], request, db)
                    }
                    answer => Ok(answer),
                }
            }
            answer => Ok(answer),
        }
    }

    fn render_with_request(
        items: &[String],
        statements: &[String],
        clause: &str,
        request: &CompilerRequest,
    ) -> Result<String, CompilerError> {
        let mut text = Self::render_through_statements(items, statements, clause, request)?;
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
        let source = Self::render_with_request(items, statements, "", request)?;
        let modules = repl_modules(request, db, source)?;
        let (inferred, clause) = match self.infer_clause(request, db, &modules) {
            Ok(inferred) => inferred,
            Err(error) => return finish_repl_modules(request, modules, Err(error)),
        };

        // Execution accepts only an error-free program, so a `main` that earned authority is rebuilt with its clause.
        let (modules, checked) = if clause.is_empty() {
            (modules, inferred)
        } else {
            finish_repl_modules(request, modules, Ok(()))?;
            drop(inferred);
            let source = Self::render_with_request(items, statements, &clause, request)?;
            let modules = repl_modules(request, db, source)?;
            match check_with_clause(request, db, &modules) {
                Ok(checked) => (modules, checked),
                Err(error) => return finish_repl_modules(request, modules, Err(error)),
            }
        };
        let CompiledMain { program, spans } = match compile_main(request, &modules, &checked) {
            Ok(compiled) => compiled,
            Err(error) => return finish_repl_modules(request, modules, Err(error)),
        };
        let modules = PreparedReplModules::new(request, modules)?;
        Ok(Built {
            modules,
            checked,
            program,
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
        let kept_items = self.items.len();
        self.items.push(entry.to_string());
        let (built, declarations) =
            match self.prepare_candidate(request, db, kept_items, self.statements.len()) {
                Ok(prepared) => prepared,
                Err(error) => {
                    self.items.truncate(kept_items);
                    return refused_entry(error);
                }
            };
        if let Err(error) = request.try_publish() {
            self.items.truncate(kept_items);
            return Err(error);
        }
        self.closure_declarations = declarations;
        self.commit_rename(built.renamed);
        self.clause = built.clause;
        Ok(EntryAnswer::Published(Answer::Quiet))
    }

    fn run_statements(
        &mut self,
        entries: &[String],
        request: &CompilerRequest,
        db: &RootDatabase,
    ) -> Result<EntryAnswer, CompilerError> {
        let kept_statements = self.statements.len();
        self.statements.extend(entries.iter().cloned());
        let (built, declarations) =
            match self.prepare_candidate(request, db, self.items.len(), kept_statements) {
                Ok(prepared) => prepared,
                Err(error) => {
                    self.statements.truncate(kept_statements);
                    return refused_entry(error);
                }
            };
        let Built {
            modules,
            checked,
            program,
            spans,
            clause,
            renamed,
        } = built;
        let units: Vec<ModuleUnit<'_>> = modules.iter().map(ModuleData::unit).collect();
        let published = self
            .first_new_instruction(renamed.as_ref(), kept_statements, &clause, &spans, request)
            .and_then(|from| {
                request.try_publish()?;
                Ok(from)
            });
        let from = match published {
            Ok(from) => from,
            Err(error) => {
                self.statements.truncate(kept_statements);
                return Err(error);
            }
        };
        // An entry that compiles to nothing (a comment) has nothing to run.
        let Some(from) = from else {
            self.commit_rename(renamed);
            self.closure_declarations = declarations;
            self.clause = clause;
            return Ok(EntryAnswer::Published(Answer::Quiet));
        };

        let transcript = Transcript::default();
        let mut audit = self.audit.take();
        if let Some(log) = audit.as_mut() {
            log.learn(&units);
            if let Ok(launch) = Launch::authorize(&checked, &modules, &self.allowance) {
                log.grown(&launch, checked.entry);
            }
        }
        let resumed = self.resume_session(&program, &checked, from, &transcript, audit.as_mut());
        self.audit = audit;
        let outcome = match resumed {
            Ok(outcome) => outcome,
            Err(error) => {
                self.statements.truncate(kept_statements);
                return Ok(EntryAnswer::Published(Answer::Rejected(Rejection::bare(
                    format!("error: {error}"),
                ))));
            }
        };
        let printed = String::from_utf8_lossy(&transcript.0.borrow()).into_owned();
        Ok(EntryAnswer::Published(match outcome {
            Ok(state) => {
                self.commit_rename(renamed);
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
                self.statements.truncate(kept_statements);
                let report = format!("{printed}{}", render_panic(&panic, &units));
                self.last_failure = Some(*panic);
                Answer::Panicked(report)
            }
        }))
    }

    /// A name like `x1` that the session does not already use anywhere.
    fn fresh_name(
        &self,
        name: &str,
        request: &CompilerRequest,
        db: &RootDatabase,
    ) -> Result<String, CompilerError> {
        let source = Self::render_with_request(&self.items, &self.statements, "", request)?;
        let result = (|| {
            let lexed = lex(request, db, &source)?;
            let mut suffix = 1u64;
            loop {
                let candidate = request.format_temporary_text(format_args!("{name}{suffix}"))?;
                if !names_identifier(request, &lexed.tokens, &source, &candidate)? {
                    return Ok(candidate);
                }
                retire_owned_text(request.control(), candidate)?;
                suffix = suffix
                    .checked_add(1)
                    .ok_or_else(|| request.fail(CompilerError::Invalidated))?;
            }
        })();
        finish_owned(request.control(), source, result, |meter, source| {
            retire_text(meter, source)
        })
    }

    fn render_through_statements(
        items: &[String],
        statements: &[String],
        clause: &str,
        request: &CompilerRequest,
    ) -> Result<PrepaidTextBuffer, CompilerError> {
        let mut text = PrepaidTextBuffer::default();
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
        Ok(text)
    }

    fn infer_clause(
        &self,
        request: &CompilerRequest,
        db: &RootDatabase,
        modules: &[ModuleData],
    ) -> Result<(PreparedTemporaryChecked, String), CompileError> {
        if let Some((code, rendered)) = render_repl_syntax_diagnostics(request, &modules[0])? {
            return Err(Rejection::new(code, rendered, None).into());
        }
        // A valid session holds no `return`, so this entry wrote it, whether or not it also fails to check.
        if returns_from_main(&modules[0].lowered.module) {
            let text = request.prepare_text(
                "error: `return` would end the session, which keeps going: bind the value instead",
            )?;
            return Err(Rejection::bare(text).into());
        }
        let inferred = project::check_modules_with_request(request, db, modules, 0)?;
        let inferred = inferred.prepare_temporary(request.control())?;
        let inferred_main = session_main(&inferred)?;
        let main_span = inferred.world.fn_info(inferred_main).span;
        // The generated `main` is bare here: its one missing-effect diagnostic gives way to the inferred clause.
        let mut complaints = inferred.module_tables[0]
            .diagnostics
            .iter()
            .filter(|diagnostic| {
                diagnostic.severity == Severity::Error
                    && !(diagnostic.code == "missing-effect" && diagnostic.span == main_span)
            });
        if let Some(lead) = complaints.next() {
            let rendered = render_repl_diagnostics(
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
            return Err(Rejection::new(lead.code, rendered, taken).into());
        }
        let entry = &inferred.effects.fns[inferred_main.0 as usize];
        let ground = &entry.ground;
        let withheld = self.allowance.missing(&inferred.world, modules, entry);
        if !withheld.is_empty() {
            let text = prepare_allowance_text(request, &withheld)?;
            return Err(Rejection::bare(text).into());
        }
        let clause = inferred
            .world
            .effects
            .clause(&inferred.world.effects.canonical(ground));
        Ok((inferred, clause))
    }

    fn prepare_candidate(
        &self,
        request: &CompilerRequest,
        db: &RootDatabase,
        kept_items: usize,
        kept_statements: usize,
    ) -> Result<(Built, Vec<RetainedClosureDeclaration>), CompileError> {
        let built = self.prepare_entry(request, db, kept_items, kept_statements)?;
        let declarations =
            prepare_closure_declarations(request, &self.closure_declarations, &built.program)?;
        Ok((built, declarations))
    }

    fn commit_rename(&mut self, renamed: Option<Renamed>) {
        if let Some(renamed) = renamed {
            self.items = renamed.items;
            self.statements = renamed.statements;
        }
    }

    /// Located by span, since register numbers shift as a session gains bindings.
    fn first_new_instruction(
        &self,
        renamed: Option<&Renamed>,
        kept_statements: usize,
        clause: &str,
        spans: &[Span],
        request: &CompilerRequest,
    ) -> Result<Option<usize>, CompilerError> {
        let (items, statements) = renamed.map_or((&self.items, &self.statements), |renamed| {
            (&renamed.items, &renamed.statements)
        });
        let start =
            Self::offset_of_with_request(items, statements, kept_statements, clause, request)?;
        Ok(spans.iter().position(|span| span.start >= start))
    }

    fn resume_session(
        &self,
        program: &Program,
        checked: &Checked,
        from: usize,
        transcript: &Transcript,
        audit: Option<&mut AuditLog>,
    ) -> Result<Result<MainState, Box<Panic>>, ExecutionError> {
        let (mut stdout, mut stderr) = (transcript, transcript);
        let mut driver = wizexec::runtime::ProductionDriver::new(
            vec!["repl".to_string()],
            self.seed,
            &mut stdout,
            &mut stderr,
        );
        // Hydration gives the entry its own runtime cells: a failed one leaves the session as it was.
        let mut audited;
        let observed: &mut dyn wizexec::runtime::RuntimeDriver = match audit {
            Some(log) => {
                audited = AuditDriver::new(&mut driver, log);
                &mut audited
            }
            None => &mut driver,
        };
        let outcome = match vm::machine(program, checked, observed, self.profile) {
            Ok(mut machine) => Ok(vm::resume_main(&mut machine, checked, from, &self.state)),
            Err(error) => Err(error),
        };
        // The transcript is in memory, whose flush cannot fail.
        let _ = wizexec::runtime::RuntimeDriver::finish(&mut driver);
        outcome
    }

    fn prepare_entry(
        &self,
        request: &CompilerRequest,
        db: &RootDatabase,
        kept_items: usize,
        kept_statements: usize,
    ) -> Result<Built, CompileError> {
        match self.compile(request, db) {
            Err(CompileError::Rejected(mut rejection)) => {
                let replacement =
                    self.take_over(&rejection, kept_items, kept_statements, request, db);
                rejection.retire_taken_with_request(request)?;
                replacement?.ok_or(CompileError::Rejected(rejection))
            }
            Ok(built) if kept_items < self.items.len() => {
                self.take_from_locals(built, kept_items, request, db)
            }
            result => result,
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
        let mut text =
            Self::render_through_statements(items, &statements[..index], clause, request)?;
        text.append(request.control(), "    ")?;
        let text = text.into_inner();
        let offset =
            u32::try_from(text.len()).map_err(|_| request.fail(CompilerError::Invalidated));
        finish_owned(request.control(), text, offset, |meter, text| {
            retire_text(meter, text)
        })
    }

    /// A build with what held a taken name before this entry renamed; `None` leaves the original refusal standing.
    fn take_over(
        &self,
        rejection: &Rejection,
        kept_items: usize,
        kept_statements: usize,
        request: &CompilerRequest,
        db: &RootDatabase,
    ) -> Result<Option<Built>, CompilerError> {
        let Some(taken) = rejection.taken.as_deref() else {
            return Ok(None);
        };
        let renamed = if kept_items == self.items.len() {
            self.take_from_bindings(kept_statements, request, db)?
        } else if rejection.code == Some("duplicate-name") {
            self.take_from_items(taken, kept_items, request, db)?
        } else {
            None
        };
        let Some(renamed) = renamed else {
            return Ok(None);
        };
        match self.compile_with(&renamed.items, &renamed.statements, request, db) {
            Ok(built) => Ok(Some(built.renaming(renamed.items, renamed.statements))),
            Err(CompileError::Rejected(mut rejection)) => {
                rejection.retire_taken_with_request(request)?;
                Ok(None)
            }
            Err(CompileError::Compiler(error)) => Err(error),
        }
    }

    /// The checker resolves past a duplicate: reads before the binder mean what held the name, reads after it mean the binder.
    fn take_from_bindings(
        &self,
        kept_statements: usize,
        request: &CompilerRequest,
        db: &RootDatabase,
    ) -> Result<Option<Renamed>, CompilerError> {
        let session = session_of(&self.items, &self.statements, "", request)?;
        let kept_end = Self::offset_of_with_request(
            &self.items,
            &self.statements,
            kept_statements,
            "",
            request,
        )?;
        let tables = &session.checked.module_tables[session.entry];
        let mut renames = Vec::new();
        let found = (|| -> Result<bool, CompilerError> {
            for diagnostic in &tables.diagnostics {
                request.work(1)?;
                if diagnostic.code != "duplicate-binding" {
                    continue;
                }
                let Some(holder) = earlier_in_scope(request, &tables.bindings, diagnostic.span)?
                else {
                    return Ok(false);
                };
                if holder.declaration.end > kept_end {
                    return Ok(false);
                }
                let fresh = self.fresh_name(&holder.name, request, db)?;
                renames.push((holder.declaration.start, fresh));
            }
            Ok(true)
        })();
        match found {
            Ok(true) => renamed_by(
                request,
                &session,
                renames,
                (&self.items, &self.statements),
                "",
            ),
            found => retire_renames(request, renames, found.map(|_| None)),
        }
    }

    /// An item takes its name outright, so its own reads mean it and only what the session kept moves.
    fn take_from_items(
        &self,
        taken: &str,
        kept_items: usize,
        request: &CompilerRequest,
        db: &RootDatabase,
    ) -> Result<Option<Renamed>, CompilerError> {
        let kept = &self.items[..kept_items];
        let session = session_of(kept, &self.statements, "", request)?;
        let kept_end = items_len(kept);
        let fresh = self.fresh_name(taken, request, db)?;
        let mut renames = Vec::new();
        for item in session.modules[session.entry].ast().written_items() {
            request.work(1)?;
            let name = match item {
                crate::ast::Item::Fn(def) => &def.name,
                crate::ast::Item::Struct(def) => &def.name,
                crate::ast::Item::Enum(def) => &def.name,
                crate::ast::Item::Const(def) => &def.name,
                crate::ast::Item::Interface(def) => &def.name,
                crate::ast::Item::Import(import) => match import.bound_name() {
                    Some(name) => name,
                    None => continue,
                },
                crate::ast::Item::Test(_)
                | crate::ast::Item::Effect(_)
                | crate::ast::Item::Foreign(_)
                | crate::ast::Item::Conform(_) => continue,
            };
            if (name.span.start as usize) < kept_end
                && text_eq(request.control(), &name.text, taken)?
            {
                renames.push((name.span.start, request.control().copy_text(&fresh)?));
            }
        }
        retire_owned_text(request.control(), fresh)?;
        let renamed = renamed_by(request, &session, renames, (kept, &self.statements), "")?;
        Ok(renamed.map(|mut renamed| {
            renamed.items.extend_from_slice(&self.items[kept_items..]);
            renamed
        }))
    }

    /// A local may shadow a function, so nothing refuses `fn y()` beside `let y`: the local is renamed to give the name up.
    fn take_from_locals(
        &self,
        built: Built,
        kept_items: usize,
        request: &CompilerRequest,
        db: &RootDatabase,
    ) -> Result<Built, CompileError> {
        let held = locals_holding_new_functions(request, &built, &self.items[..kept_items])?;
        if held.is_empty() {
            return Ok(built);
        }
        let mut renames = Vec::new();
        for (declaration, name) in held {
            let fresh = self.fresh_name(&name, request, db)?;
            retire_owned_text(request.control(), name)?;
            renames.push((declaration, fresh));
        }
        let session = session_of(&self.items, &self.statements, &built.clause, request)?;
        let renamed = renamed_by(
            request,
            &session,
            renames,
            (&self.items, &self.statements),
            &built.clause,
        )?;
        drop(built);
        let Some(renamed) = renamed else {
            let text = request
                .prepare_text("error: a local holds this function's name and cannot give it up")?;
            return Err(Rejection::bare(text).into());
        };
        let built = self.compile_with(&renamed.items, &renamed.statements, request, db)?;
        Ok(built.renaming(renamed.items, renamed.statements))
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

/// What one entry wrote to both guest streams, in the order the guest wrote it.
#[derive(Default)]
struct Transcript(RefCell<Vec<u8>>);

impl Write for &Transcript {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.borrow_mut().write(bytes)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[derive(Debug)]
struct RetainedClosureDeclaration {
    site: (wizir::ids::ModuleId, wizir::ids::ClosureId),
    params: Vec<wizir::code::ParamDecl>,
    captures: Vec<wizir::code::CaptureDecl>,
}

/// Why an entry was refused: the code the session decides on, and the prose a person reads.
#[derive(Debug)]
pub struct Rejection {
    /// The leading diagnostic's code, when a diagnostic produced this.
    pub code: Option<&'static str>,
    pub text: String,
    diagnostics: u64,
    /// The name the entry could not have, when the session already holds it.
    taken: Option<String>,
}

/// Diagnostics rendered for a person, and how many of them the text holds.
#[derive(Debug, PartialEq)]
struct Rendered {
    text: String,
    diagnostics: u64,
}

impl Rejection {
    fn new(code: &'static str, rendered: Rendered, taken: Option<String>) -> Self {
        Self {
            code: Some(code),
            text: rendered.text,
            diagnostics: rendered.diagnostics,
            taken,
        }
    }

    /// A refusal that is the session's own rule rather than a diagnostic.
    fn bare(text: String) -> Self {
        Self {
            code: None,
            text,
            diagnostics: 0,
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
            CompileError::Rejected(rejection) => Self::Rejected(rejection),
        }
    }
}

impl fmt::Display for ReplError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Allowance(error) => error.fmt(formatter),
            Self::Compiler(error) => error.fmt(formatter),
            Self::Rejected(rejection) => rejection.fmt(formatter),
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
    fn from(rejection: Rejection) -> Self {
        Self::Rejected(rejection)
    }
}

#[derive(Debug)]
pub enum Answer {
    /// An item, or a statement with no value.
    Quiet,
    /// The program does not check, in `wzi check`'s words.
    Rejected(Rejection),
    Printed(String),
    Panicked(String),
}

enum EntryAnswer {
    Prepared(Answer),
    Published(Answer),
}

#[must_use = "keep the prepared module collection alive until its last use"]
struct PreparedReplModules {
    modules: Vec<ModuleData>,
}

impl PreparedReplModules {
    fn new(request: &CompilerRequest, modules: Vec<ModuleData>) -> Result<Self, CompilerError> {
        let retirement = request.poll().and_then(|()| {
            project::charge_module_data_collection_retirement_walk(request, &modules)
        });
        match retirement {
            Ok(()) => Ok(Self { modules }),
            Err(error) => {
                drop(modules);
                Err(error)
            }
        }
    }
}

impl std::ops::Deref for PreparedReplModules {
    type Target = [ModuleData];

    fn deref(&self) -> &Self::Target {
        &self.modules
    }
}

#[must_use = "publish or drop the prepared REPL build"]
struct Built {
    modules: PreparedReplModules,
    checked: PreparedTemporaryChecked,
    program: Program,
    /// One span per instruction, so the next entry can find where it begins.
    spans: Vec<Span>,
    clause: String,
    renamed: Option<Renamed>,
}

impl Built {
    fn renaming(mut self, items: Vec<String>, statements: Vec<String>) -> Self {
        self.renamed = Some(Renamed { items, statements });
        self
    }
}

struct CompiledMain {
    program: Program,
    spans: Vec<Span>,
}

struct Renamed {
    items: Vec<String>,
    statements: Vec<String>,
}

/// Whether an entry is still open, so the session keeps reading before it decides anything.
pub fn incomplete(text: &str) -> Result<bool, CompilerError> {
    let request = CompilerRequest::new(CompilerProfile::default());
    let db = RootDatabase::default();
    let incomplete = incomplete_with_request(&request, &db, text)?;
    request.try_publish()?;
    Ok(incomplete)
}

pub fn run(
    repl: &mut Repl,
    input: &mut dyn std::io::BufRead,
    output: &mut dyn Write,
) -> std::io::Result<()> {
    writeln!(
        output,
        "Wizzy {}. :help for commands",
        env!("CARGO_PKG_VERSION")
    )?;
    let mut line = String::new();
    let mut entry = String::new();
    let mut request = CompilerRequest::new(CompilerProfile::default());
    let mut db = RootDatabase::default();
    loop {
        write!(output, "{}", if entry.is_empty() { "> " } else { "... " })?;
        output.flush()?;
        line.clear();
        if input.read_line(&mut line)? == 0 {
            writeln!(output)?;
            return Ok(());
        }
        if !entry.is_empty() {
            entry.push('\n');
        }
        entry.push_str(line.trim_end_matches(['\r', '\n']));
        match incomplete_with_request(&request, &db, &entry) {
            Ok(true) => continue,
            Ok(false) => {}
            Err(error) => {
                write_compiler_error(output, &error)?;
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
                    Ok(source) => write!(output, "{source}")?,
                    Err(error) => write_compiler_error(output, &error)?,
                }
                continue;
            }
            ":help" => {
                writeln!(
                    output,
                    ":source  the session as one file\n:quit    leave\n\nAnything else is Wizzy: a declaration is remembered, a statement runs, an\nexpression runs and prints. A name written again takes over, and what held\nit keeps its value under a new one."
                )?;
                continue;
            }
            _ => {}
        }
        match repl.feed_with_request(entry, &current_request, &current_db) {
            Ok(Answer::Quiet) => {}
            Ok(Answer::Printed(text)) => write!(output, "{text}")?,
            Ok(Answer::Rejected(rejection)) => writeln!(output, "{rejection}")?,
            Ok(Answer::Panicked(report)) => writeln!(output, "{report}")?,
            Err(error) => write_compiler_error(output, &error)?,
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

/// The first significant token, and whether it touches what follows: a leading `-` or a negation.
fn first_kind(
    request: &CompilerRequest,
    db: &RootDatabase,
    entry: &str,
) -> Result<Option<(TokenKind, bool)>, CompilerError> {
    let lexed = lex(request, db, entry)?;
    let tokens = &lexed.tokens;
    let Some(first) = tokens.iter().position(|token| is_significant(token.kind)) else {
        return Ok(None);
    };
    let flush_right = tokens
        .get(first + 1)
        .is_some_and(|token| is_significant(token.kind));
    Ok(Some((tokens[first].kind, flush_right)))
}

// A top-level `let` would be a constant, and a session can compute a binding's value, so `let` stays out.
fn is_item(entry: &str) -> bool {
    let head = entry.trim_start();
    [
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
    ]
    .iter()
    .any(|keyword| head.starts_with(keyword))
}

/// Each local a function after `kept_items` must take its name from at the end of `main`: where it is declared, and the name.
fn locals_holding_new_functions(
    request: &CompilerRequest,
    built: &Built,
    kept_items: &[String],
) -> Result<Vec<(u32, String)>, CompilerError> {
    let entry_start = items_len(kept_items);
    request.work(u64_len(request.control(), kept_items.len())?)?;
    let module = built.modules[0].ast();
    let mut main_end = 0;
    for item in module.written_items() {
        request.work(1)?;
        if let crate::ast::Item::Fn(def) = item
            && def.name.text == "main"
        {
            main_end = module.expr(def.body).span.end.saturating_sub(1);
        }
    }
    let mut held = Vec::new();
    for item in module.written_items() {
        request.work(1)?;
        let crate::ast::Item::Fn(def) = item else {
            continue;
        };
        if (def.name.span.start as usize) < entry_start || def.name.text == "main" {
            continue;
        }
        for binding in &built.checked.module_tables[0].bindings {
            request.work(1)?;
            if binding.visible_from <= main_end
                && binding.over.start <= main_end
                && main_end < binding.over.end
                && text_eq(request.control(), &binding.name, &def.name.text)?
            {
                let name = request.control().copy_text(&def.name.text)?;
                held.push((binding.declaration.start, name));
                break;
            }
        }
    }
    Ok(held)
}

fn repl_modules(
    request: &CompilerRequest,
    db: &RootDatabase,
    source: String,
) -> Result<Vec<ModuleData>, CompileError> {
    project::admit_module_data_owner(request)?;
    let module = project::analyze_source_with_request(
        request,
        db,
        "repl",
        "repl.wzi",
        source,
        crate::level::Level::CURRENT,
    )?;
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

fn check_with_clause(
    request: &CompilerRequest,
    db: &RootDatabase,
    modules: &[ModuleData],
) -> Result<PreparedTemporaryChecked, CompileError> {
    let checked = project::check_modules_with_request(request, db, modules, 0)?;
    let checked = checked.prepare_temporary(request.control())?;
    let mut complaints = checked.module_tables[0]
        .diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.severity == Severity::Error);
    if let Some(lead) = complaints.next() {
        let rendered = render_repl_diagnostics(
            request,
            &modules[0],
            std::iter::once(lead).chain(complaints),
        )?;
        return Err(Rejection::new(lead.code, rendered, None).into());
    }
    Ok(checked)
}

fn compile_main(
    request: &CompilerRequest,
    modules: &[ModuleData],
    checked: &Checked,
) -> Result<CompiledMain, CompileError> {
    let units: Vec<ModuleUnit<'_>> = modules.iter().map(ModuleData::unit).collect();
    let program = match vm::compile_session(checked, &units) {
        Ok(program) => program,
        Err(error) => {
            let text = prepare_vm_compile_text(request, &error)?;
            return Err(Rejection::bare(text).into());
        }
    };
    let spans = program
        .main_fn()
        .and_then(|lowered| program.fn_body(lowered))
        .map(|body| program.body(body).spans.clone())
        .ok_or(CompilerError::Invalidated)?;
    Ok(CompiledMain { program, spans })
}

fn refused_entry(error: CompileError) -> Result<EntryAnswer, CompilerError> {
    match error {
        CompileError::Rejected(rejection) => Ok(EntryAnswer::Prepared(Answer::Rejected(rejection))),
        CompileError::Compiler(error) => Err(error),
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
            &request.control().copy_text("repl.wzi")?,
            &request.control().copy_text(source)?,
            crate::level::Level::CURRENT,
        )?;
        request.lex(db, file)
    })
}

fn names_identifier(
    request: &CompilerRequest,
    tokens: &[Token],
    source: &str,
    name: &str,
) -> Result<bool, CompilerError> {
    for token in tokens {
        request.work(1)?;
        if token.kind == TokenKind::Ident
            && text_eq(request.control(), token.span.text(source), name)?
        {
            return Ok(true);
        }
    }
    Ok(false)
}

fn render_repl_syntax_diagnostics(
    request: &CompilerRequest,
    module: &ModuleData,
) -> Result<Option<(&'static str, Rendered)>, CompilerError> {
    let diagnostics = module.syntax_diagnostics_in(request.control())?;
    let rendered = match diagnostics.first() {
        Some(first) => render_repl_diagnostics(request, module, diagnostics.iter())
            .map(|rendered| Some((first.code, rendered))),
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

fn session_main(checked: &Checked) -> Result<FnId, CompilerError> {
    checked
        .world
        .module(checked.entry)
        .values
        .get("main")
        .and_then(ValueDef::sole_fn)
        .ok_or(CompilerError::Invalidated)
}

fn render_repl_diagnostics<'diagnostics>(
    request: &CompilerRequest,
    module: &ModuleData,
    diagnostics: impl IntoIterator<Item = &'diagnostics Diagnostic>,
) -> Result<Rendered, CompilerError> {
    let source = crate::diagnostics::Source::new_with_request(request, "repl", &module.source)?;
    let rendered = request.run_external_callback(|| {
        let mut answer = request.answer()?;
        let mut shown = 0u64;
        for diagnostic in diagnostics {
            request.work(1)?;
            if shown != 0 {
                answer.push_str("\n\n")?;
            }
            source.render_into(diagnostic, &mut answer)?;
            shown += 1;
        }
        Ok(Rendered {
            text: answer.finish()?,
            diagnostics: shown,
        })
    });
    source.retire().and(rendered)
}

fn prepare_allowance_text(
    request: &CompilerRequest,
    withheld: &Withheld,
) -> Result<String, CompilerError> {
    let mut answer = request.answer()?;
    if !withheld.effects.is_empty() {
        answer.push_str("error: this entry uses ")?;
        for (index, effect) in withheld.effects.iter().enumerate() {
            if index != 0 {
                answer.push_str(", ")?;
            }
            answer.push_str(effect)?;
        }
        answer.push_str(
            ", which the session was not allowed
  = help: start the session with ",
        )?;
        for (index, effect) in withheld.effects.iter().enumerate() {
            if index != 0 {
                answer.push_str(" ")?;
            }
            answer.push_str("--allow ")?;
            answer.push_str(effect)?;
        }
        answer.push_str(" to grant it")?;
    }
    for (index, used) in withheld.ambient.iter().enumerate() {
        if index != 0 || !withheld.effects.is_empty() {
            answer.push_str(
                "
",
            )?;
        }
        answer.push_str("error: this entry uses ")?;
        answer.push_str(&used.effect)?;
        answer.push_str(" ambiently, and `--allow ")?;
        answer.push_str(&used.grant)?;
        answer.push_str(
            "` bounds only a capability
  = help: pass a capability to the code that needs ",
        )?;
        answer.push_str(&used.effect)?;
        answer.push_str(", or allow `")?;
        answer.push_str(&used.effect)?;
        answer.push_str("` without a target")?;
    }
    for (index, reach) in withheld.native.iter().enumerate() {
        if index != 0 || !withheld.effects.is_empty() || !withheld.ambient.is_empty() {
            answer.push_str("\n")?;
        }
        answer.push_str("error: this entry uses the ")?;
        answer.push_str(reach.class.name())?;
        answer.push_str(" binding `")?;
        answer.push_str(&reach.binding)?;
        answer.push_str("`, ")?;
        answer.push_str(reach.hazard())?;
        answer.push_str(
            ", and the session was not allowed it
  = help: a session holds no lock, so no binding loads in it: run the program with `wzi run --allow native:",
        )?;
        answer.push_str(&reach.binding)?;
        answer.push_str("`")?;
    }
    if withheld.unknown {
        if !withheld.effects.is_empty()
            || !withheld.ambient.is_empty()
            || !withheld.native.is_empty()
        {
            answer.push_str("\n")?;
        }
        answer.push_str(
            "error: this entry uses code whose effects are not fully known, so the session's grants cannot be shown to cover it",
        )?;
    }
    answer.finish()
}

fn prepare_closure_declarations(
    request: &CompilerRequest,
    previous: &[RetainedClosureDeclaration],
    program: &Program,
) -> Result<Vec<RetainedClosureDeclaration>, CompileError> {
    let meter = request.control();
    refuse_changed_declarations(request, previous, program)?;
    meter.nodes(1)?;
    let mut declarations = RetirementPermit::new(meter, 1)?.create(Vec::new);
    reserve_vec(
        meter,
        declarations.as_mut(),
        &mut 0,
        program.closure_bodies.len(),
    )?;
    for body in program.bodies() {
        meter.work(1)?;
        // A session compiles erased, so each closure site has one body.
        let Some((module, site, _)) = body.site else {
            continue;
        };
        let declaration = retained_declaration(meter, (module, site), body)?;
        meter.poll()?;
        declarations.as_mut().push(declaration);
    }
    meter.work(2)?;
    for declaration in previous.iter().chain(declarations.as_ref().iter()) {
        meter.work(3 + declaration.params.len() as u64 + declaration.captures.len() as u64)?;
    }
    meter.poll()?;
    Ok(declarations.into_inner())
}

fn session_of(
    items: &[String],
    statements: &[String],
    clause: &str,
    request: &CompilerRequest,
) -> Result<Session, CompilerError> {
    let source = Repl::render_with_request(items, statements, clause, request)?;
    let session = Session::from_buffer_with_request(request, "repl.wzi", &source);
    finish_owned(request.control(), source, session, |meter, source| {
        retire_text(meter, source)
    })
}

/// The binding the one at `declaration` duplicates, as the checker saw them: same name, same scope, written before it.
fn earlier_in_scope<'tables>(
    request: &CompilerRequest,
    bindings: &'tables [Binding],
    declaration: Span,
) -> Result<Option<&'tables Binding>, CompilerError> {
    let Some(duplicate) = bindings
        .iter()
        .find(|binding| binding.declaration == declaration)
    else {
        return Ok(None);
    };
    let mut earlier = None;
    for binding in bindings {
        request.work(1)?;
        if binding.over == duplicate.over
            && binding.declaration.start < declaration.start
            && text_eq(request.control(), &binding.name, &duplicate.name)?
        {
            earlier = Some(binding);
        }
    }
    Ok(earlier)
}

/// The texts `session` was rendered from, after renaming what is declared at each offset by what resolves to it; `None` when the rename refuses.
fn renamed_by(
    request: &CompilerRequest,
    session: &Session,
    renames: Vec<(u32, String)>,
    (items, statements): (&[String], &[String]),
    clause: &str,
) -> Result<Option<Renamed>, CompilerError> {
    if renames.is_empty() {
        return Ok(None);
    }
    let change = session.rename_declarations_with_request(request, &renames);
    let change = match retire_renames(request, renames, Ok(change))? {
        Ok(change) => change,
        Err(RenameError::Rejected(failure)) => {
            failure.retire_with_request(request)?;
            return Ok(None);
        }
        Err(RenameError::Compiler(error)) => return Err(error),
    };
    let renamed = renamed_texts(request, &change, (items, statements), clause);
    change.retire_with_request(request)?;
    renamed.map(Some)
}

fn renamed_texts(
    request: &CompilerRequest,
    change: &WorkspaceChange,
    (items, statements): (&[String], &[String]),
    clause: &str,
) -> Result<Renamed, CompilerError> {
    let mut edits = change.edits.iter().flat_map(|file| &file.edits).peekable();
    let mut renamed = Renamed {
        items: Vec::with_capacity(items.len()),
        statements: Vec::with_capacity(statements.len()),
    };
    let mut at = 0;
    for item in items {
        renamed.items.push(edited(item, at, &mut edits, request)?);
        at += item.len()
            + "

"
            .len();
    }
    at = Repl::offset_of_with_request(items, statements, 0, clause, request)? as usize;
    for statement in statements {
        renamed
            .statements
            .push(edited(statement, at, &mut edits, request)?);
        at += statement.len()
            + "
    "
            .len();
    }
    if edits.next().is_some() {
        return Err(request.fail(CompilerError::Invalidated));
    }
    Ok(renamed)
}

fn retire_renames<R>(
    request: &CompilerRequest,
    renames: Vec<(u32, String)>,
    result: Result<R, CompilerError>,
) -> Result<R, CompilerError> {
    finish_owned(request.control(), renames, result, |meter, renames| {
        renames
            .iter()
            .try_for_each(|(_, fresh)| retire_text(meter, fresh))
    })
}

/// `text`, which begins at byte `at` of the source the edits are against, with the edits that fall inside it.
fn edited<'edits>(
    text: &str,
    at: usize,
    edits: &mut std::iter::Peekable<impl Iterator<Item = &'edits TextEdit>>,
    request: &CompilerRequest,
) -> Result<String, CompilerError> {
    let mut result = PrepaidTextBuffer::default();
    let mut copied_to = 0;
    while let Some(edit) = edits.next_if(|edit| (edit.span.start as usize) < at + text.len()) {
        request.work(1)?;
        let Some(start) = (edit.span.start as usize).checked_sub(at) else {
            return Err(request.fail(CompilerError::Invalidated));
        };
        result.append(request.control(), &text[copied_to..start])?;
        result.append(request.control(), &edit.replacement)?;
        copied_to = edit.span.end as usize - at;
    }
    result.append(request.control(), &text[copied_to..])?;
    request.poll()?;
    Ok(result.into_inner())
}

fn items_len(items: &[String]) -> usize {
    items
        .iter()
        .map(|item| {
            item.len()
                + "

"
                .len()
        })
        .sum()
}

fn incomplete_with_request(
    request: &CompilerRequest,
    db: &RootDatabase,
    text: &str,
) -> Result<bool, CompilerError> {
    let lexed = request.control().speculate(|| lex(request, db, text))?;
    let multiline_opens = lexed
        .tokens
        .iter()
        .filter(|token| {
            token.kind == TokenKind::StringOpen && token.span.text(text).ends_with("\"\"\"")
        })
        .count();
    let multiline_closes = lexed
        .tokens
        .iter()
        .filter(|token| token.kind == TokenKind::StringClose && token.span.text(text) == "\"\"\"")
        .count();
    if multiline_opens > multiline_closes {
        return Ok(true);
    }
    let kinds: Vec<TokenKind> = lexed
        .tokens
        .iter()
        .map(|token| token.kind)
        .filter(|kind| is_significant(*kind))
        .collect();
    let mut depth = 0i32;
    for kind in &kinds {
        match kind {
            TokenKind::LBrace | TokenKind::LParen | TokenKind::LBracket => depth += 1,
            TokenKind::RBrace | TokenKind::RParen | TokenKind::RBracket => depth -= 1,
            _ => {}
        }
    }
    // [spec/01](../../../docs/spec/01-lexical.md): an open delimiter or a continuing last token keeps a line open.
    if depth > 0 {
        return Ok(true);
    }
    if kinds
        .last()
        .is_some_and(|kind| crate::syntax::parser::continues_after(*kind))
    {
        return Ok(true);
    }
    // A declaration is finished when its body is: `fn f()` alone waits for `-> Int` or `{`.
    let head = kinds.iter().find(|kind| **kind != TokenKind::Pub).copied();
    if matches!(
        head,
        Some(
            TokenKind::Fn
                | TokenKind::Test
                | TokenKind::Struct
                | TokenKind::Enum
                | TokenKind::Resource
                | TokenKind::Opaque
                | TokenKind::Interface
                | TokenKind::Conform
        )
    ) {
        return Ok(!kinds.contains(&TokenKind::RBrace));
    }
    Ok(false)
}

fn write_compiler_error(output: &mut dyn Write, error: &CompilerError) -> std::io::Result<()> {
    writeln!(output, "error[{}]: {error}", error.code())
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

fn is_significant(kind: TokenKind) -> bool {
    !matches!(
        kind,
        TokenKind::Whitespace
            | TokenKind::Newline
            | TokenKind::Comment
            | TokenKind::DocComment
            | TokenKind::Eof
    )
}

fn prepare_vm_compile_text(
    request: &CompilerRequest,
    error: &impl std::fmt::Display,
) -> Result<String, CompilerError> {
    let mut answer = request.answer()?;
    answer.push_str("error: ")?;
    answer.push_format(format_args!("{error}"))?;
    answer.finish()
}

fn refuse_changed_declarations(
    request: &CompilerRequest,
    previous: &[RetainedClosureDeclaration],
    program: &Program,
) -> Result<(), CompileError> {
    let meter = request.control();
    for declaration in previous {
        meter.lookup(12)?;
        meter.work((declaration.params.len() + declaration.captures.len()) as u64)?;
        let compatible = program
            .closure_bodies
            .get(&(declaration.site.0.0, declaration.site.1, 0))
            .is_some_and(|id| {
                let body = program.body(*id);
                body.params == declaration.params && body.captures == declaration.captures
            });
        if !compatible {
            let text =
                prepare_vm_compile_text(request, &"a retained closure's declaration changed")?;
            return Err(Rejection::bare(text).into());
        }
    }
    Ok(())
}

fn retained_declaration(
    meter: &(impl Budget + ?Sized),
    site: (wizir::ids::ModuleId, wizir::ids::ClosureId),
    body: &CompiledBody,
) -> Result<RetainedClosureDeclaration, CompilerError> {
    meter.nodes(3)?;
    let owner = RetirementPermit::new(
        meter,
        3 + body.params.len() as u64 + body.captures.len() as u64,
    )?;
    let params = metered_copy(meter, &body.params)?;
    let captures = metered_copy(meter, &body.captures)?;
    Ok(owner
        .create(|| RetainedClosureDeclaration {
            site,
            params,
            captures,
        })
        .into_inner())
}

fn metered_copy<T: Copy>(
    meter: &(impl Budget + ?Sized),
    values: &[T],
) -> Result<Vec<T>, CompilerError> {
    let mut copied = RetirementPermit::new(meter, 1)?.create(Vec::new);
    reserve_vec(meter, copied.as_mut(), &mut 0, values.len())?;
    for &value in values {
        meter.work(1)?;
        copied.as_mut().push(value);
    }
    Ok(copied.into_inner())
}
