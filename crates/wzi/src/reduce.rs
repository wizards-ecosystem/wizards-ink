//! `wzi reduce`: hierarchical delta debugging (Misherghi and Su, ICSE 2006) kept syntax-guided as Perses keeps it
//! (Sun et al., ICSE 2018). Each tree level costs ddmin's O(n^2) test runs at worst, O(k log n) when k elements matter.

mod project;

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;

use wizc::level::Level;
use wizc::syntax::kind::NodeKind as N;
use wizc::syntax::lexer::Lexed;
use wizc::syntax::parser::Parsed;
use wizc::syntax::token::{Token, TokenKind as T};
use wizc::syntax::tree::{NodeId, SyntaxTree};
use wizexec::io::io_reason;
use wizexec::runtime::host::{ExitStatus, HostIo, HostOp, Reply, SpawnSpec, Stdio};
use wizir::span::Span;

use super::{Format, edit, fail, plural};
use wizhost::console::{self, eoutln, outln};
use wizhost::transaction::scaffold::ClaimedPath;

const LITERALS: [&str; 3] = ["0", "false", "\"\""];

#[derive(clap::Args)]
pub(super) struct Reduction {
    /// A source file or a project directory containing wzi.toml
    file: PathBuf,
    /// Seconds one run of the test may take; a run that takes longer is not interesting
    #[arg(long, default_value_t = 10, value_parser = clap::value_parser!(u64).range(1..))]
    timeout: u64,
    /// The most test runs to make; the smallest program found by then is the result
    #[arg(long, default_value_t = 2000, value_parser = clap::value_parser!(u32).range(1..))]
    max_runs: u32,
    /// Overwrite a single input file. Projects always go to a new `<name>.reduced` directory
    #[arg(long)]
    in_place: bool,
    /// The test, after `--`: exit status 0 means a candidate is still interesting. It runs in a
    /// temporary directory on a copy; `{}` stands for the copy's path, otherwise appended
    #[arg(last = true, required = true, value_name = "TEST")]
    test: Vec<String>,
}

enum Stop {
    Ceiling,
    Failed(String),
}

pub(super) fn reduce(args: &Reduction) -> ExitCode {
    if args.file.is_dir() {
        return project::reduce(args);
    }
    let original = match std::fs::read(&args.file).and_then(wizexec::io::utf8) {
        Ok(text) => text,
        Err(error) => {
            return refuse(&format!("{}: {}", args.file.display(), io_reason(&error)));
        }
    };
    let level = match super::package_level(&args.file) {
        Ok(level) => level,
        Err(error) => return fail(Format::Human, error),
    };
    if wizc::fmt::format_at(&original, level).is_err() {
        return refuse(&format!(
            "{} does not parse: the reducer keeps every candidate parsing, so it starts from a program that does",
            args.file.display()
        ));
    }
    let mut test = match Test::new(args, Input::File) {
        Ok(test) => test,
        Err(message) => return refuse(&message),
    };
    let initial = test.file(&original);
    if let Err(message) = test.require_interesting(&args.file, initial) {
        return refuse(&message);
    }
    let (best, stopped) = minimize(original.clone(), level, |text| test.file(text));
    let target = if args.in_place {
        args.file.clone()
    } else {
        let mut name = args.file.file_stem().unwrap_or_default().to_os_string();
        name.push("_reduced.wzi");
        args.file.with_file_name(name)
    };
    let expected = args.in_place.then_some(original.as_bytes());
    if let Err(failure) = edit::publish(&target, best.as_bytes(), expected) {
        return fail(Format::Human, failure);
    }
    let change = format!(
        "{} lines to {}",
        original.lines().count(),
        best.lines().count()
    );
    report(args, &test, &change, &target, stopped)
}

fn report(
    args: &Reduction,
    test: &Test,
    change: &str,
    target: &Path,
    stopped: Result<(), Stop>,
) -> ExitCode {
    let mut lines = vec![format!(
        "reduced {} from {change} in {} test run{}: {}",
        args.file.display(),
        test.runs,
        plural(test.runs as usize),
        target.display()
    )];
    if test.timeouts > 0 {
        lines.push(format!(
            "{} run{} passed the {}-second timeout and counted as not interesting",
            test.timeouts,
            plural(test.timeouts as usize),
            args.timeout
        ));
    }
    let code = match stopped {
        Ok(()) => ExitCode::SUCCESS,
        Err(Stop::Ceiling) => {
            lines.push(format!(
                "stopped at the ceiling of {} runs; reducing the result again continues",
                args.max_runs
            ));
            ExitCode::SUCCESS
        }
        Err(Stop::Failed(message)) => {
            return console::exit(
                outln!("{}", lines.join("\n")).and_then(|()| eoutln!("error: {message}")),
                ExitCode::FAILURE,
            );
        }
    };
    console::exit(outln!("{}", lines.join("\n")), code)
}

fn refuse(message: &str) -> ExitCode {
    console::exit(eoutln!("error: {message}"), ExitCode::FAILURE)
}

fn minimize(
    best: String,
    level: Level,
    mut interesting: impl FnMut(&str) -> Result<bool, Stop>,
) -> (String, Result<(), Stop>) {
    let mut search = Search {
        best,
        level,
        interesting: &mut interesting,
        seen: HashSet::new(),
    };
    let stopped = search.fixed_point();
    (search.best, stopped)
}

struct Search<'test> {
    best: String,
    level: Level,
    interesting: &'test mut dyn FnMut(&str) -> Result<bool, Stop>,
    seen: HashSet<[u8; 32]>,
}

impl Search<'_> {
    fn fixed_point(&mut self) -> Result<(), Stop> {
        self.strip_comments()?;
        loop {
            let before = self.best.len();
            self.delete_by_level()?;
            self.replace_nodes()?;
            if self.best.len() == before {
                return Ok(());
            }
        }
    }

    /// A candidate is printed from its own syntax tree by the formatter, which also refuses one that does not parse;
    /// only a strictly smaller one is run, so the search ends.
    fn adopt(&mut self, raw: &str) -> Result<bool, Stop> {
        let Ok(candidate) = wizc::fmt::format_at(raw, self.level) else {
            return Ok(false);
        };
        if candidate.len() >= self.best.len()
            || !self
                .seen
                .insert(wizexec::sha256::sha256(candidate.as_bytes()))
            || !(self.interesting)(&candidate)?
        {
            return Ok(false);
        }
        self.best = candidate;
        Ok(true)
    }

    fn strip_comments(&mut self) -> Result<(), Stop> {
        let program = Program::parse(&self.best, self.level)?;
        let cuts: Vec<Edit> = program
            .lexed
            .tokens
            .iter()
            .filter(|token| matches!(token.kind, T::Comment | T::DocComment))
            .map(|token| Edit::cut(token.span.start, token.span.end))
            .collect();
        if !cuts.is_empty() {
            self.adopt(&apply(&program.text, cuts))?;
        }
        Ok(())
    }

    /// HDD: the elements of every list one level down the tree at a time, all levels top-down.
    fn delete_by_level(&mut self) -> Result<(), Stop> {
        let mut depth = 1;
        loop {
            let program = Program::parse(&self.best, self.level)?;
            if program
                .order
                .iter()
                .all(|&node| program.depth(node) < depth)
            {
                return Ok(());
            }
            let groups: Vec<Vec<NodeId>> = program
                .order
                .iter()
                .filter(|&&node| program.depth(node) + 1 == depth)
                .map(|&parent| program.elements(parent))
                .filter(|elements| !elements.is_empty())
                .collect();
            let count = groups.iter().map(Vec::len).sum();
            ddmin(count, |removed| {
                let mut edits = Vec::new();
                let mut at = 0;
                for group in &groups {
                    program.cuts(group, &removed[at..at + group.len()], &mut edits);
                    at += group.len();
                }
                self.adopt(&apply(&program.text, edits))
            })?;
            depth += 1;
        }
    }

    /// Each node in pre-order gets its replacements tried; an adopted one is tried again in its new place.
    fn replace_nodes(&mut self) -> Result<(), Stop> {
        let mut program = Program::parse(&self.best, self.level)?;
        let mut at = 0;
        while let Some(&node) = program.order.get(at) {
            let mut adopted = false;
            for candidate in program.replacements(node) {
                if self.adopt(&candidate)? {
                    adopted = true;
                    break;
                }
            }
            if adopted {
                program = Program::parse(&self.best, self.level)?;
            } else {
                at += 1;
            }
        }
        Ok(())
    }
}

/// Zeller and Hildebrandt's ddmin (TSE 2002) over which of `count` elements to remove, after first trying all.
fn ddmin(count: usize, mut adopt: impl FnMut(&[bool]) -> Result<bool, Stop>) -> Result<(), Stop> {
    if count == 0 || adopt(&vec![true; count])? {
        return Ok(());
    }
    let mut removed = vec![false; count];
    let mut chunks = 2;
    loop {
        let kept: Vec<usize> = (0..count).filter(|&index| !removed[index]).collect();
        if kept.len() < 2 {
            return Ok(());
        }
        chunks = chunks.min(kept.len());
        let parts: Vec<&[usize]> = kept.chunks(kept.len().div_ceil(chunks)).collect();
        let mut reduced = false;
        for part in &parts {
            let mut trial = vec![true; count];
            for &index in *part {
                trial[index] = false;
            }
            if adopt(&trial)? {
                removed = trial;
                chunks = 2;
                reduced = true;
                break;
            }
        }
        if !reduced && parts.len() > 2 {
            for part in &parts {
                let mut trial = removed.clone();
                for &index in *part {
                    trial[index] = true;
                }
                if adopt(&trial)? {
                    removed = trial;
                    chunks = (chunks - 1).max(2);
                    reduced = true;
                    break;
                }
            }
        }
        if !reduced {
            if chunks == kept.len() {
                return Ok(());
            }
            chunks = (chunks * 2).min(kept.len());
        }
    }
}

struct Program {
    text: String,
    lexed: Arc<Lexed>,
    parsed: Arc<Parsed>,
    order: Vec<NodeId>,
    parents: Vec<Option<NodeId>>,
    depths: Vec<usize>,
}

impl Program {
    fn parse(text: &str, level: Level) -> Result<Self, Stop> {
        let failed = |error: wizc::compiler_control::CompilerError| {
            Stop::Failed(format!(
                "the current candidate does not parse again: {error}"
            ))
        };
        let lexed = wizc::syntax::lex(text, level).map_err(failed)?;
        let parsed = wizc::syntax::parse(text, level).map_err(failed)?;
        let tree = &parsed.tree;
        let mut order = Vec::with_capacity(tree.nodes.len());
        let mut parents = vec![None; tree.nodes.len()];
        let mut depths = vec![0; tree.nodes.len()];
        let mut pending = vec![tree.root];
        while let Some(node) = pending.pop() {
            order.push(node);
            let children: Vec<NodeId> = tree.child_nodes(node).collect();
            for &child in children.iter().rev() {
                parents[child.0 as usize] = Some(node);
                depths[child.0 as usize] = depths[node.0 as usize] + 1;
                pending.push(child);
            }
        }
        Ok(Self {
            text: text.to_owned(),
            lexed,
            parsed,
            order,
            parents,
            depths,
        })
    }

    fn tree(&self) -> &SyntaxTree {
        &self.parsed.tree
    }

    fn kind(&self, node: NodeId) -> N {
        self.tree().kind(node)
    }

    fn depth(&self, node: NodeId) -> usize {
        self.depths[node.0 as usize]
    }

    fn parent(&self, node: NodeId) -> Option<NodeId> {
        self.parents[node.0 as usize]
    }

    fn span(&self, node: NodeId) -> Span {
        self.tree().node(node).span
    }

    fn text_of(&self, node: NodeId) -> &str {
        self.span(node).text(&self.text)
    }

    fn tokens(&self, node: NodeId) -> impl Iterator<Item = &Token> {
        self.tree()
            .tokens(&self.lexed, node)
            .filter(|token| !matches!(token.kind, T::Newline | T::Eof))
    }

    fn elements(&self, parent: NodeId) -> Vec<NodeId> {
        let kind = self.kind(parent);
        self.tree()
            .child_nodes(parent)
            .filter(|&child| is_element(kind, self.kind(child)))
            .collect()
    }

    /// Removes the `removed` elements of one list with their separators: each takes the text up to the next element,
    /// and those after the last kept one the text back to its end, so no separator is left dangling.
    fn cuts(&self, elements: &[NodeId], removed: &[bool], edits: &mut Vec<Edit>) {
        let spans: Vec<Span> = elements.iter().map(|&node| self.span(node)).collect();
        let Some(last_kept) = (0..spans.len()).rev().find(|&index| !removed[index]) else {
            if let (Some(first), Some(last)) = (spans.first(), spans.last()) {
                edits.push(Edit::cut(first.start, last.end));
            }
            return;
        };
        for index in (0..spans.len()).filter(|&index| removed[index]) {
            edits.push(if index < last_kept {
                Edit::cut(spans[index].start, spans[index + 1].start)
            } else {
                Edit::cut(spans[last_kept].end, spans[index].end)
            });
        }
    }

    fn replacements(&self, node: NodeId) -> Vec<String> {
        let kind = self.kind(node);
        let span = self.span(node);
        let mut candidates = Vec::new();
        if is_expression(kind) && !matches!(kind, N::NameExpr | N::LiteralExpr | N::HoleExpr) {
            let mut inner = Vec::new();
            self.subexpressions(node, &mut inner);
            for sub in inner {
                candidates.push(self.replaced(span, self.text_of(sub)));
            }
            for literal in LITERALS {
                if literal.len() < (span.end - span.start) as usize {
                    candidates.push(self.replaced(span, literal));
                }
            }
        }
        if self
            .parent(node)
            .is_some_and(|parent| self.kind(parent) == N::Block)
        {
            for block in self.blocks_of(node) {
                candidates.push(self.replaced(span, self.body(block)));
            }
            if let Some((pattern, value)) = self.binding(node) {
                candidates.extend(self.inlined(node, pattern, value));
                candidates.push(self.replaced(span, self.text_of(value)));
            }
        }
        candidates
    }

    fn replaced(&self, span: Span, with: &str) -> String {
        apply(
            &self.text,
            vec![Edit {
                start: span.start as usize,
                end: span.end as usize,
                with: with.to_owned(),
            }],
        )
    }

    /// The nearest expressions under `node`, reaching through arguments, arms, holes and a block's tail.
    fn subexpressions(&self, node: NodeId, found: &mut Vec<NodeId>) {
        for child in self.tree().child_nodes(node) {
            match self.kind(child) {
                kind if is_expression(kind) => found.push(child),
                N::Block => {
                    if let Some(tail) = self.tree().child_nodes(child).last()
                        && self.kind(tail) == N::ExprStmt
                    {
                        self.subexpressions(tail, found);
                    }
                }
                N::ExprStmt
                | N::ArgList
                | N::Arg
                | N::MatchArm
                | N::MapEntry
                | N::StringHole
                | N::LetCondition => self.subexpressions(child, found),
                _ => {}
            }
        }
    }

    /// The blocks a statement runs: a loop's body, or those of the `if` or `scope` it holds.
    fn blocks_of(&self, statement: NodeId) -> Vec<NodeId> {
        let holder = match self.kind(statement) {
            N::ForStmt | N::WhileStmt | N::LoopStmt => statement,
            N::ExprStmt => match self.tree().child_nodes(statement).next() {
                Some(expression) => expression,
                None => return Vec::new(),
            },
            _ => return Vec::new(),
        };
        self.tree().nodes_of(holder, N::Block).collect()
    }

    fn body(&self, block: NodeId) -> &str {
        let statements: Vec<NodeId> = self.tree().child_nodes(block).collect();
        match (statements.first(), statements.last()) {
            (Some(&first), Some(&last)) => {
                &self.text[self.span(first).start as usize..self.span(last).end as usize]
            }
            _ => "",
        }
    }

    fn binding(&self, statement: NodeId) -> Option<(NodeId, NodeId)> {
        if self.kind(statement) != N::LetStmt {
            return None;
        }
        let mut children = self.tree().child_nodes(statement);
        let pattern = children.next()?;
        let value = children.last()?;
        is_expression(self.kind(value)).then_some((pattern, value))
    }

    fn inlined(&self, statement: NodeId, pattern: NodeId, value: NodeId) -> Option<String> {
        if self.tokens(statement).next()?.kind != T::Let {
            return None;
        }
        let name = self.lone_name(pattern, N::PathPat)?;
        let value = if needs_parentheses(self.kind(value)) {
            format!("({})", self.text_of(value))
        } else {
            self.text_of(value).to_owned()
        };
        let block = self.parent(statement)?;
        let statements = self.elements(block);
        let index = statements.iter().position(|&node| node == statement)?;
        let mut edits = Vec::new();
        let mut pending: Vec<NodeId> = statements[index + 1..].to_vec();
        while let Some(node) = pending.pop() {
            if self.lone_name(node, N::NameExpr) == Some(name) {
                let span = self.span(node);
                edits.push(Edit {
                    start: span.start as usize,
                    end: span.end as usize,
                    with: value.clone(),
                });
            } else {
                pending.extend(self.tree().child_nodes(node));
            }
        }
        if edits.is_empty() {
            return None;
        }
        let removed: Vec<bool> = statements.iter().map(|&node| node == statement).collect();
        self.cuts(&statements, &removed, &mut edits);
        Some(apply(&self.text, edits))
    }

    fn lone_name(&self, node: NodeId, kind: N) -> Option<&str> {
        if self.kind(node) != kind || self.tree().child_nodes(node).next().is_some() {
            return None;
        }
        let mut tokens = self.tokens(node);
        match (tokens.next(), tokens.next()) {
            (Some(token), None) if token.kind == T::Ident => Some(token.span.text(&self.text)),
            _ => None,
        }
    }
}

fn is_expression(kind: N) -> bool {
    matches!(
        kind,
        N::NameExpr
            | N::LiteralExpr
            | N::HoleExpr
            | N::StringExpr
            | N::ParenExpr
            | N::TupleExpr
            | N::ListExpr
            | N::MapExpr
            | N::UnaryExpr
            | N::BinaryExpr
            | N::RefExpr
            | N::CallExpr
            | N::FieldExpr
            | N::IndexExpr
            | N::RangeExpr
            | N::IfExpr
            | N::MatchExpr
            | N::ClosureExpr
            | N::TryExpr
            | N::SpawnExpr
            | N::ScopeExpr
            | N::SuperviseExpr
    )
}

fn needs_parentheses(kind: N) -> bool {
    !matches!(
        kind,
        N::NameExpr
            | N::LiteralExpr
            | N::StringExpr
            | N::ParenExpr
            | N::TupleExpr
            | N::ListExpr
            | N::MapExpr
            | N::CallExpr
            | N::FieldExpr
            | N::IndexExpr
    )
}

/// The lists whose elements a level removes: items, statements, arms, fields, variants, parameters, arguments.
fn is_element(parent: N, child: N) -> bool {
    match parent {
        N::MatchExpr => child == N::MatchArm,
        N::StructItem => child == N::FieldDef,
        N::EnumItem => child == N::VariantDef,
        N::InterfaceItem => child == N::RequirementItem,
        N::ConformItem => child == N::FnItem,
        N::Module
        | N::Block
        | N::ParamList
        | N::ArgList
        | N::GenericParamList
        | N::TypeArgList
        | N::ListExpr
        | N::TupleExpr
        | N::MapExpr
        | N::UsesClause
        | N::PatArgList
        | N::TuplePat => true,
        _ => false,
    }
}

struct Edit {
    start: usize,
    end: usize,
    with: String,
}

impl Edit {
    fn cut(start: u32, end: u32) -> Self {
        Self {
            start: start as usize,
            end: end as usize,
            with: String::new(),
        }
    }
}

/// Edits never overlap except cuts, which join.
fn apply(text: &str, mut edits: Vec<Edit>) -> String {
    edits.sort_by_key(|edit| (edit.start, edit.end));
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0;
    for edit in edits {
        if edit.start > cursor {
            out.push_str(&text[cursor..edit.start]);
        }
        out.push_str(&edit.with);
        cursor = cursor.max(edit.end);
    }
    out.push_str(&text[cursor..]);
    out
}

#[derive(Clone, Copy)]
enum Input {
    File,
    Project,
}

struct Test {
    input: Input,
    command: SpawnSpec,
    directory: ClaimedPath,
    candidate: PathBuf,
    timeout: u64,
    ceiling: u32,
    runs: u32,
    timeouts: u32,
    last: Option<ExitStatus>,
}

impl Test {
    fn new(args: &Reduction, input: Input) -> Result<Self, String> {
        let Some((program, rest)) = args.test.split_first() else {
            return Err("the test command is empty".to_owned());
        };
        let name = match input {
            Input::File => args
                .file
                .file_name()
                .ok_or_else(|| format!("{} names no file", args.file.display()))?
                .to_str()
                .ok_or("the file name is not UTF-8")?,
            Input::Project => "project",
        };
        let (cwd, directory) = scratch_directory()?;
        let candidate = Path::new(&cwd).join(name);
        let path = candidate.to_str().expect("both path components are UTF-8");
        let cwd = match input {
            Input::File => cwd,
            Input::Project => path.to_owned(),
        };
        let mut argv = vec![program.clone()];
        let mut inserted = false;
        for arg in rest {
            if arg == "{}" {
                argv.push(path.to_owned());
                inserted = true;
            } else {
                argv.push(arg.clone());
            }
        }
        if !inserted {
            argv.push(path.to_owned());
        }
        let command = SpawnSpec {
            exe: program.clone(),
            argv,
            cwd,
            env: std::env::vars_os()
                .filter_map(|(key, value)| {
                    Some((key.into_string().ok()?, value.into_string().ok()?))
                })
                .collect(),
            stdin: Stdio::Null,
            stdout: Stdio::Null,
            stderr: Stdio::Null,
        };
        Ok(Self {
            input,
            command,
            directory,
            candidate,
            timeout: args.timeout,
            ceiling: args.max_runs,
            runs: 0,
            timeouts: 0,
            last: None,
        })
    }

    fn require_interesting(&self, path: &Path, initial: Result<bool, Stop>) -> Result<(), String> {
        match initial {
            Ok(true) => Ok(()),
            Ok(false) => Err(format!(
                "the test does not find {} interesting: {}",
                path.display(),
                self.verdict()
            )),
            Err(Stop::Failed(message)) => Err(message),
            Err(Stop::Ceiling) => Err("--max-runs allows no run".to_owned()),
        }
    }

    fn ready(&self) -> Result<(), Stop> {
        if self.runs == self.ceiling {
            return Err(Stop::Ceiling);
        }
        self.directory
            .verify_directory("reducer directory")
            .map_err(|error| Stop::Failed(error.to_string()))
    }

    fn file(&mut self, text: &str) -> Result<bool, Stop> {
        self.ready()?;
        wizhost::transaction::publish(&self.candidate, text.as_bytes(), None)
            .map_err(|failure| Stop::Failed(failure.message))?;
        self.execute()
    }

    fn execute(&mut self) -> Result<bool, Stop> {
        let mut host = HostIo::default();
        let result = self.run(&mut host);
        host.finish();
        self.last = result.map_err(|error| {
            Stop::Failed(format!(
                "the test {}: {}",
                self.command.exe,
                io_reason(&error)
            ))
        })?;
        if self.last.is_none() {
            self.timeouts += 1;
        }
        Ok(self.last == Some(ExitStatus::Exited(0)))
    }

    fn run(&mut self, host: &mut HostIo) -> std::io::Result<Option<ExitStatus>> {
        let child = host.spawn(&self.command)?.child;
        self.runs += 1;
        host.submit(&HostOp::Wait { child });
        let mut left = self.timeout;
        while left > 0 {
            let seconds = left.min(86_400);
            host.submit(&HostOp::Sleep { ms: seconds * 1000 });
            let completions = host.complete(true);
            if completions.is_empty() {
                return Err(std::io::ErrorKind::Interrupted.into());
            }
            for completion in completions {
                match completion.result? {
                    Reply::Exit(status) => return Ok(Some(status)),
                    Reply::Done => {}
                    _ => unreachable!("only a process wait and a timer were submitted"),
                }
            }
            left -= seconds;
        }
        Ok(None)
    }

    fn verdict(&self) -> String {
        match self.last {
            None => format!("it ran past the {}-second timeout", self.timeout),
            Some(ExitStatus::Exited(code)) => {
                format!("expected exit status 0 for the original, got {code}")
            }
            Some(ExitStatus::Signaled(signal)) => {
                format!("expected exit status 0 for the original, received signal {signal}")
            }
        }
    }
}

impl Drop for Test {
    fn drop(&mut self) {
        if let Err(error) = self
            .directory
            .verify_directory("reducer directory")
            .and_then(|()| match self.input {
                Input::File => std::fs::remove_dir_all(self.directory.path()),
                Input::Project => std::fs::remove_dir(self.directory.path()),
            })
            && error.kind() != std::io::ErrorKind::NotFound
        {
            let _ = eoutln!(
                "warning: {} is left behind: {}",
                self.directory.path().display(),
                io_reason(&error)
            );
        }
    }
}

fn scratch_directory() -> Result<(String, ClaimedPath), String> {
    let mut random = [0u8; 8];
    getrandom::fill(&mut random).map_err(|_| "the system's random source failed".to_owned())?;
    let path = std::env::temp_dir().join(format!("wzi-reduce-{:016x}", u64::from_le_bytes(random)));
    let directory = std::path::absolute(&path)
        .map_err(|error| format!("{}: {}", path.display(), io_reason(&error)))?
        .into_os_string()
        .into_string()
        .map_err(|_| "the temporary directory name is not UTF-8")?;
    let claimed = ClaimedPath::directory(Path::new(&directory))
        .map_err(|error| format!("{directory}: {}", io_reason(&error)))?;
    Ok((directory, claimed))
}
