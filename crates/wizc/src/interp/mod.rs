pub mod builtins;
pub mod eval;
pub mod value;

mod key;

use std::io::Write;

use crate::ast;
use crate::check::Checked;
use crate::check::types::ModuleId;
use crate::span::Span;
use eval::{Interp, Signal};

/// What the tree-walker says when it meets something only the VM implements.
/// The tree-walker is the v0.1 reference backend and is frozen there; green
/// threads need frames that are data, which is the VM's whole design.
pub const VM_ONLY: &str = "structured concurrency needs the bytecode VM: drop `--tree-walk`";

/// One loaded module: name, on-disk path, source, and lowered AST.
pub struct ModuleUnit<'a> {
    pub name: String,
    pub path: String,
    pub source: &'a str,
    pub ast: &'a ast::Module,
}

pub struct Panic {
    pub message: String,
    pub module: ModuleId,
    pub span: Span,
    pub stack: Vec<StackEntry>,
}

#[derive(Clone)]
pub struct StackEntry {
    pub name: String,
    pub module: ModuleId,
    pub span: Span,
}

pub struct TestOutcome {
    /// Every test, in the order they were written.
    pub tests: Vec<TestRun>,
}

impl TestOutcome {
    pub fn passed(&self) -> usize {
        self.tests.iter().filter(|t| t.failure.is_none()).count()
    }

    pub fn failed(&self) -> usize {
        self.tests.iter().filter(|t| t.failure.is_some()).count()
    }
}

/// One test block, and what running it produced.
///
/// The output is captured per test rather than written straight through.
/// Sharing one stream meant everything printed arrived in a single block
/// before any result line, with nothing to say which test wrote which line —
/// and the block's order and the result lines' order were not even the same.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct TestRun {
    pub name: String,
    /// What this test printed.
    pub output: String,
    /// The rendered panic, when it failed.
    pub failure: Option<String>,
}

/// Runs `fn main()` of the entry module. `Err` is a rendered panic report.
///
/// `seed` fixes every draw `std.random` makes. Scheduling is deterministic
/// already, so a program with a seed is reproducible from it
/// ([ADR-0030](../../../../docs/decisions/0030-deterministic-simulation.md)).
pub fn run_main(
    checked: &Checked,
    units: &[ModuleUnit],
    args: Vec<String>,
    seed: u64,
    out: &mut dyn Write,
) -> Result<(), String> {
    let entry = checked.entry;
    let Some(main) = checked.main_fn() else {
        return Err(format!(
            "error: `{}` has no `fn main()`",
            unit_of(units, entry).path
        ));
    };
    let mut interp = Interp::new(checked, units, args, seed, out);
    match interp.call_named_fn(main) {
        Ok(_) => Ok(()),
        Err(signal) => match *signal {
            Signal::Panic(panic) => Err(render_panic(&panic, units)),
            _ => unreachable!("only panics escape a top-level call"),
        },
    }
}

/// The test blocks a filter selects, in the order they were written. `None`
/// selects every one, and a filter selects the tests whose name contains it.
///
/// One rule in one place, so the two backends cannot disagree about which
/// tests a run covered.
pub fn selected(checked: &Checked, filter: Option<&str>) -> Vec<usize> {
    (0..checked.world.tests.len())
        .filter(|&index| match filter {
            Some(text) => checked.world.tests[index].name.contains(text),
            None => true,
        })
        .collect()
}

/// Runs the selected `test` blocks, each on its own output.
pub fn run_tests(
    checked: &Checked,
    units: &[ModuleUnit],
    seed: u64,
    filter: Option<&str>,
) -> TestOutcome {
    let mut tests = Vec::new();
    for index in selected(checked, filter) {
        let name = checked.world.tests[index].name.clone();
        let mut captured = Vec::new();
        let mut interp = Interp::new(checked, units, Vec::new(), seed, &mut captured);
        let failure = match interp.call_test(index) {
            Ok(()) => None,
            Err(signal) => match *signal {
                Signal::Panic(panic) => Some(render_panic(&panic, units)),
                _ => unreachable!("only panics escape a test"),
            },
        };
        tests.push(TestRun {
            name,
            output: String::from_utf8_lossy(&captured).into_owned(),
            failure,
        });
    }
    TestOutcome { tests }
}

fn unit_of<'a>(units: &'a [ModuleUnit<'a>], module: ModuleId) -> &'a ModuleUnit<'a> {
    let index = module.0 as usize - crate::check::world::STD_MODULES;
    units.get(index).unwrap_or_else(|| {
        panic!(
            "every module the checker saw needs a unit to run — assemble the program with `project::with_prelude`"
        )
    })
}

pub fn render_panic(panic: &Panic, units: &[ModuleUnit]) -> String {
    let mut out = format!("panic: {}\n", panic.message);
    out.push_str(&format!(
        "  --> {}\n",
        locate(units, panic.module, panic.span)
    ));
    // A runaway recursion has thousands of identical frames, and the ones
    // worth reading are at the two ends: where it stopped, and how it got
    // started. The middle is counted rather than printed.
    let frames: Vec<&StackEntry> = panic.stack.iter().rev().collect();
    let frame = |entry: &StackEntry, out: &mut String| {
        out.push_str(&format!(
            "  in {} at {}\n",
            entry.name,
            locate(units, entry.module, entry.span)
        ));
    };
    if frames.len() <= TRACE_ENDS * 2 + 1 {
        for entry in frames {
            frame(entry, &mut out);
        }
    } else {
        for entry in &frames[..TRACE_ENDS] {
            frame(entry, &mut out);
        }
        out.push_str(&format!(
            "  ... {} more frames ...\n",
            frames.len() - TRACE_ENDS * 2
        ));
        for entry in &frames[frames.len() - TRACE_ENDS..] {
            frame(entry, &mut out);
        }
    }
    out
}

/// How many frames to print at each end of a long stack trace.
const TRACE_ENDS: usize = 8;

fn locate(units: &[ModuleUnit], module: ModuleId, span: Span) -> String {
    let unit = unit_of(units, module);
    let index = line_index::LineIndex::new(unit.source);
    let pos = index.line_col(line_index::TextSize::new(span.start));
    format!("{}:{}:{}", unit.path, pos.line + 1, pos.col + 1)
}
