use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::rc::Rc;

use crate::prim::{Fail, Outcome, binary};
use crate::render;
use crate::rule::Rule;
use crate::seq::{Holds, Seq};
use crate::table::Table;
use crate::term::{
    ArgKind, BinOp, Callee, Closer, Code, Loop, Mode, Pat, Place, Prim, Program, Proj, Root, Site,
    Stmt, T, Term, UnOp,
};
use crate::value::{
    Capability, Captured, ChanRef, Closure, Datum, Loc, Tag, Value, Width, equal, integer_order,
    owns_leaf, tags,
};

mod components;
mod files;
pub mod net;
pub mod process;
mod tasks;

use tasks::{Chan, Handle, Op, ScopeState, Task};

/// `[R-SCHEDULE]`: the fuel a task holds when it is selected, in units of back-edges and entries.
pub const SLICE: u32 = 4000;

/// What a launch gives the machine: `L`, and how `D.choose` answers.
#[derive(Debug)]
pub struct Input {
    pub limit: u32,
    pub schedule: Schedule,
}

/// `[P-DRIVER]`'s host requests the machine issues, each answered by the world the run was given; the
/// machine maps every reply to a guest value by `[P-HOST]`. A path is the text the guest named.
pub trait Driver: crate::files::Files + crate::host::Host {
    fn stdout(&mut self, octets: &[u8]) -> Result<(), HostError>;
    fn stderr(&mut self, text: &str) -> Result<(), HostError>;
    fn flush(&mut self) -> Result<(), HostError>;
    fn args(&mut self) -> Vec<String>;
    /// The path of the executable the process runs, where the host has one.
    fn executable(&mut self) -> Option<String>;
    fn fs_read(&mut self, path: &str) -> Result<String, HostError>;
    fn fs_write(&mut self, path: &str, text: &str) -> Result<(), HostError>;
    fn fs_read_bytes(&mut self, path: &str) -> Result<Vec<u8>, HostError>;
    fn fs_write_bytes(&mut self, path: &str, octets: &[u8]) -> Result<(), HostError>;
    fn fs_exists(&mut self, path: &str) -> bool;
    fn fs_list(&mut self, path: &str) -> Result<Vec<String>, HostError>;
    /// `is-terminal(stream)`.
    fn is_terminal(&mut self, stream: Stream) -> bool;
    fn revoke(&mut self, id: i64);
    fn components(&self) -> Rc<dyn crate::foreign::Components>;
    fn native(
        &mut self,
        call: &str,
        trust: crate::foreign::Trust,
        arguments: &[Value],
    ) -> std::io::Result<crate::foreign::Answer>;
    /// `env(name)`.
    fn env_var(&mut self, name: &str) -> Option<String>;
    /// `env-vars`: the names `admits` lets the capability see that are valid Unicode.
    fn env_names(&mut self, admits: &dyn Fn(&str) -> bool) -> Vec<String>;
    fn monotonic(&mut self) -> i64;
    fn signal(&mut self) -> Option<HostSignal>;
    /// The wall clock in milliseconds since the Unix epoch.
    fn now(&mut self) -> i64;
    fn entropy(&mut self) -> u64;
    /// `count` octets of secret-grade randomness.
    fn secret_bytes(&mut self, count: usize) -> Result<Vec<u8>, HostError>;
    /// `exit(code)`, recorded before the run terminates.
    fn exit(&mut self, code: u8);
}

/// A host request that failed, by the kind `[P-HOST]` maps and the host's own message.
#[derive(Clone, Debug)]
pub struct HostError {
    pub kind: HostErrorKind,
    pub message: String,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum HostErrorKind {
    NotFound,
    PermissionDenied,
    Unsupported,
    Other,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum HostSignal {
    Interrupt,
    Terminate,
}

/// A standard stream, in the order of `io.Stream`'s variants.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Stream {
    Input,
    Output,
    Error,
}

/// `[R-SCHEDULE]`'s `D.choose`: production FIFO, a recorded sequence of chosen task ids replayed, or a prefix
/// replayed and FIFO after it, which an exploration of every schedule extends one decision at a time.
#[derive(Clone, Debug)]
pub enum Schedule {
    Fifo,
    Replay(Vec<u32>),
    Explore(Vec<u32>),
}

/// How far a run may go, and every how many steps the owners are counted, at the end only when `watch` is zero;
/// a leaf retired twice is caught at the step either way.
#[derive(Clone, Copy, Debug)]
pub struct Budget {
    pub steps: u64,
    pub watch: u64,
}

#[derive(Debug)]
pub struct Run {
    pub stdout: Vec<u8>,
    pub stderr: String,
    pub exit: u8,
    pub steps: u64,
    pub fired: Vec<Rule>,
    /// The task each scheduling decision chose, in order.
    pub decisions: Vec<u32>,
    /// The tasks each scheduling decision could have chosen, in `ready` order.
    pub offered: Vec<Vec<u32>>,
}

#[derive(Debug)]
pub enum Stop {
    Outside(String),
    Budget {
        steps: u64,
    },
    Stuck(Box<Stuck>),
    /// A replayed decision named a task this machine did not list as runnable, or the replay ran out.
    Diverged {
        decision: usize,
        wanted: Option<u32>,
        runnable: Vec<u32>,
    },
}

/// No rule applies, or a monitor saw a proposition fail: a counterexample to T1, T4, T10 or T11.
#[derive(Debug)]
pub struct Stuck {
    pub rule: Rule,
    pub monitor: Monitor,
    pub redex: String,
    pub trail: Vec<Rule>,
}

#[derive(Debug)]
pub enum Monitor {
    Outside,
    /// T1: the machine has no transition.
    NoRule,
    /// T4: a read of the hole a move or a taken `inout` place left.
    HoleRead,
    /// T10: a linear leaf with no owner or more than one.
    Owners {
        tag: Tag,
        count: usize,
    },
    /// T10: a write over a place that still owns a linear leaf.
    Overwritten,
    /// T11: a leaf retired a second time.
    RetiredTwice(Tag),
    /// T11: leaves built and never retired when the machine finished.
    Unretired(Vec<Tag>),
    /// T7: a scope left, or the machine finished, while a task it owns could still run.
    NotQuiescent,
}

/// An elaboration can exceed the oracle's coverage or find a checked program with no rule.
#[derive(Debug)]
pub enum Refusal {
    Outside(String),
    Stuck(String),
}

/// `[E-PROGRAM]` may describe infinitely many closed instances. Expansion adds terms only,
/// without running the program or consuming a scheduling step.
pub trait Instantiate {
    fn instantiate(&mut self, program: &mut Program, code: u32) -> Result<(), Refusal>;
}

pub fn run(
    program: &mut Program,
    source: &mut dyn Instantiate,
    input: &Input,
    driver: &mut dyn Driver,
    budget: Budget,
) -> Result<Run, Stop> {
    let mut machine = Machine::new(program, source, input, driver, budget);
    machine.start()?;
    while machine.finished.is_none() {
        machine.advance()?;
    }
    machine.abandon_left_waits();
    machine.count_owners().map_err(Stop::from)?;
    machine.quiescent().map_err(Stop::from)?;
    if let Schedule::Replay(wanted) | Schedule::Explore(wanted) = &input.schedule
        && machine.decisions.len() < wanted.len()
    {
        return Err(Stop::Diverged {
            decision: machine.decisions.len(),
            wanted: wanted.get(machine.decisions.len()).copied(),
            runnable: Vec::new(),
        });
    }
    let stranded = machine.stranded();
    let unretired: Vec<Tag> = (0..machine.retired.len())
        .filter(|&index| !machine.retired[index])
        .map(|index| Tag(index as u64))
        .filter(|tag| !stranded.contains(tag))
        .collect();
    if !unretired.is_empty() {
        return Err(Stop::Stuck(Box::new(machine.stuck(
            Rule::RMain,
            Monitor::Unretired(unretired),
            "the machine finished".to_string(),
        ))));
    }
    let (exit, failure) = machine.finished.take().expect("a finished machine");
    let mut stderr = std::mem::take(&mut machine.stderr);
    if let Some(failure) = failure {
        stderr.push_str(&failure);
        stderr.push('\n');
    }
    Ok(Run {
        stdout: std::mem::take(&mut machine.stdout),
        stderr,
        exit,
        steps: machine.steps,
        fired: Rule::ALL
            .iter()
            .copied()
            .filter(|rule| machine.fired[*rule as usize] > 0)
            .collect(),
        decisions: std::mem::take(&mut machine.decisions),
        offered: std::mem::take(&mut machine.offered),
    })
}

impl From<Stuck> for Stop {
    fn from(stuck: Stuck) -> Self {
        match stuck.monitor {
            Monitor::Outside => Self::Outside(stuck.redex),
            _ => Self::Stuck(Box::new(stuck)),
        }
    }
}

/// `[G-SIGNAL]`, for the signals the sequential fragment raises.
#[derive(Debug)]
enum Signal {
    Return(Value, Site),
    Break(Site),
    Continue(Site),
    Fail(Box<Failure>),
}

impl Signal {
    /// Where a `close` it calls on its way out is called.
    fn site(&self) -> Site {
        match self {
            Self::Return(_, site) | Self::Break(site) | Self::Continue(site) => *site,
            Self::Fail(failure) => failure.left,
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Failure {
    pub(crate) kind: Kind,
    pub(crate) message: String,
    pub(crate) site: Site,
    pub(crate) stack: Vec<(Rc<str>, Site)>,
    /// The operation the frame it is unwinding left, which is where a `close` that frame calls is called.
    left: Site,
    pub(crate) suppressed: Vec<Self>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Kind {
    Panic,
    Limit { limit: u32, attempted: u64 },
    ComponentFuel(u64),
    ComponentTrap,
    Terminate(u8),
    Cancel,
    Deadlock,
}

#[derive(Debug)]
enum Control {
    Eval(T),
    Value(Value),
    Signal(Signal),
    /// A woken task performs the operation on top of its frames again.
    Retry,
    Idle,
}

/// One entry of a running plan: a `Close[d]` of a leaf, or the release of a binding's channels, the step
/// at which `[R-CHANNEL]` may retire one.
#[derive(Debug)]
enum Entry {
    Close(Value),
    Release(Vec<Rc<ChanRef>>),
}

#[derive(Clone, Debug)]
enum Slot {
    Empty,
    Val(Value),
    /// A read parameter, a guard's tentative binding: it may be read and never owns.
    Loan(Value),
}

#[derive(Debug)]
struct Act {
    base: usize,
    closure: Option<Rc<Closure>>,
}

#[derive(Clone, Debug)]
enum Base {
    Loc(Loc),
    Captured(usize, usize),
}

#[derive(Clone, Debug)]
enum Step {
    Field(u32),
    Index(i64, Site),
    Key(Value, Site),
    /// `p.index(range)`: the octets a `Bytes` range selects.
    Range {
        start: i64,
        end: i64,
        inclusive: bool,
        site: Site,
    },
}

/// A place whose indices are values: `[R-CALL]` fixes one before it takes or checks it.
#[derive(Clone, Debug)]
struct Fixed {
    base: Base,
    path: Vec<Step>,
}

enum HostAction {
    Ready(Outcome),
    Pending(crate::host::HostOp),
}

#[derive(Debug)]
struct HostCall {
    prim: Prim,
    values: Vec<Value>,
    writeback: Vec<(Fixed, bool)>,
    temps: Vec<Value>,
    site: Site,
}

fn denial(program: &Program, name: &str, required: &str, granted: &str, enforcer: &str) -> Value {
    let types = program.capabilities;
    let index = program.data[types.enforcer as usize]
        .ctors
        .iter()
        .position(|ctor| &*ctor.name == enforcer)
        .expect("the prelude declares each host enforcer");
    Value::datum(
        types.denial,
        0,
        vec![
            Value::str(name),
            Value::str(required),
            Value::str(granted),
            Value::datum(types.enforcer, index as u32, vec![]),
        ],
    )
}

enum Fault {
    Panic(String, Site),
    Hole,
    Overwritten,
    NoRule(&'static str),
}

#[derive(Debug)]
enum Use {
    Read,
    Move,
    Assign(Option<BinOp>, T, Site),
    Arg,
}

#[derive(Debug)]
enum Awaiting {
    Callee,
    Value(u32),
    Temp(u32),
    Loan(u32),
    Inout(u32, bool),
}

#[derive(Debug)]
enum Got {
    Value(Value),
    Temp(Value),
    Loan(Fixed),
    Inout(Fixed, bool),
}

#[derive(Debug)]
struct Args {
    term: T,
    next: usize,
    callee: Option<Value>,
    got: Vec<(u32, Got)>,
    awaiting: Awaiting,
}

#[derive(Debug)]
struct Scope {
    declared: Vec<u32>,
    site: Site,
    kind: ScopeKind,
}

#[derive(Debug)]
enum ScopeKind {
    Block {
        term: T,
        next: usize,
    },
    Body,
    Entry {
        inout: Vec<u32>,
        retiring: Option<u32>,
    },
}

#[derive(Debug)]
struct Return {
    writeback: Vec<(Fixed, u32)>,
    temps: Vec<Value>,
    permit: bool,
    /// A task's thunk, which has no line of its own on the stack.
    root: bool,
}

#[derive(Debug)]
enum Iter {
    List {
        items: Seq<Value>,
        next: usize,
    },
    Range {
        next: i64,
        end: i64,
        inclusive: bool,
    },
    /// A `Stride` counting down from `next` to `last`, which ends it.
    Down {
        next: i64,
        last: i64,
    },
    Done,
}

/// A running cleanup plan: its leaves are values, not places (`[S-CLEANUP-PLAN]`). `floor` counts the
/// scopes its task had open when it began, below which its shield keeps cancellation out.
#[derive(Debug)]
struct Clean {
    plan: VecDeque<Entry>,
    site: Site,
    mode: CleanMode,
    floor: usize,
}

#[derive(Debug)]
enum CleanMode {
    Normal(Pending),
    Unwind(Box<Failure>),
}

#[derive(Debug)]
enum Pending {
    Value(Value),
    Eval(T),
    Signal(Signal),
}

#[derive(Default, Debug)]
struct Matched {
    binds: BTreeMap<(u32, u32), Value>,
    drops: Vec<Value>,
    retired: Vec<Tag>,
}

/// The evaluation contexts of `[R-CONTEXT]`, the owners of `[R-CLEAN]` and the call boundary of `[R-CALL]`.
#[derive(Debug)]
enum Frame {
    Main,
    Seq {
        term: T,
        next: usize,
        done: Vec<Value>,
    },
    Unary(UnOp, Site),
    BinaryLeft(T),
    BinaryRight(T, Value),
    Field(u32, Site),
    RangeStart(T),
    RangeEnd(T, Value),
    If(T),
    Match(T),
    Guard {
        term: T,
        arm: usize,
        scrutinee: Value,
        matched: Matched,
    },
    Scope(Scope),
    Bind {
        term: T,
        index: usize,
    },
    Assign(Fixed, Option<(BinOp, Value)>, Site),
    Evaluate(Site),
    Place {
        place: Rc<Place>,
        done: Vec<Step>,
        then: Use,
        site: Site,
    },
    Args(Args),
    Return(Return),
    ReturnValue(Site),
    IterStart(T),
    Iterate(T, Iter),
    WhileCond(T),
    WhileBody(T),
    Forever(T),
    Clean(Clean),
    Constant {
        id: u32,
        dep: usize,
    },
    ConstInit(u32),
    Inline(Site),
    /// A spawned task's root: its result is delivered to its handle here.
    TaskRoot,
    Spawn(Site),
    /// An open `scope`, by its id.
    ScopeBody(u32, Site),
    SupervisePolicy(T),
    SuperviseThunk(u32, Site),
    /// A suspending operation, performed again when its task wakes.
    Op(Op),
}

#[derive(Clone, Debug)]
enum Forced {
    Unforced,
    Forcing,
    Value(Value),
    Failed(Box<Failure>),
}

/// The registers of the running task; a task that is not running keeps them in its `Task`.
#[derive(Debug)]
struct Regs {
    control: Control,
    frames: Vec<Frame>,
    acts: Vec<Act>,
    store: Vec<Slot>,
    stack: Vec<(Rc<str>, Site)>,
    calls: u32,
    fuel: u32,
    /// Where the task gave up its slice.
    due: Option<Site>,
}

struct Machine<'program> {
    program: &'program mut Program,
    source: &'program mut dyn Instantiate,
    input: &'program Input,
    driver: &'program mut dyn Driver,
    control: Control,
    frames: Vec<Frame>,
    acts: Vec<Act>,
    store: Vec<Slot>,
    cells: Vec<Value>,
    stack: Vec<(Rc<str>, Site)>,
    calls: u32,
    fuel: u32,
    /// Where the fuel reached zero: the task is descheduled there at its next step.
    due: Option<Site>,
    tasks: Vec<Option<Task>>,
    current: Option<u32>,
    ready: VecDeque<u32>,
    host_waits: BTreeMap<u64, u32>,
    decisions: Vec<u32>,
    offered: Vec<Vec<u32>>,
    scopes: Vec<Option<ScopeState>>,
    handles: Vec<Handle>,
    chans: Vec<Option<Chan>>,
    /// `[R-TERMINATE]`'s primary once a task requested it, and the causes suppressed on it so far.
    primary: Option<Box<Failure>>,
    initiator: Option<u32>,
    terminated: Vec<Failure>,
    stopped: Option<Stop>,
    consts: Vec<Forced>,
    stdout: Vec<u8>,
    stderr: String,
    remembered: Option<Vec<String>>,
    directories: Vec<(u64, std::rc::Weak<u64>)>,
    revoked: Vec<bool>,
    process: process::State,
    retired: Vec<bool>,
    fired: Vec<u64>,
    trail: VecDeque<Rule>,
    budget: Budget,
    dirty: Vec<components::Entry>,
    steps: u64,
    finished: Option<(u8, Option<String>)>,
}

type Stepped = Result<(), Stuck>;

impl<'program> Machine<'program> {
    fn new(
        program: &'program mut Program,
        source: &'program mut dyn Instantiate,
        input: &'program Input,
        driver: &'program mut dyn Driver,
        budget: Budget,
    ) -> Self {
        let consts = vec![Forced::Unforced; program.consts.len()];
        Self {
            program,
            source,
            input,
            driver,
            control: Control::Idle,
            frames: Vec::new(),
            acts: Vec::new(),
            store: Vec::new(),
            cells: Vec::new(),
            stack: Vec::new(),
            calls: 0,
            fuel: SLICE,
            due: None,
            tasks: vec![Some(Task::root())],
            current: Some(0),
            ready: VecDeque::new(),
            host_waits: BTreeMap::new(),
            decisions: Vec::new(),
            offered: Vec::new(),
            scopes: Vec::new(),
            handles: Vec::new(),
            chans: Vec::new(),
            primary: None,
            initiator: None,
            terminated: Vec::new(),
            stopped: None,
            consts,
            stdout: Vec::new(),
            stderr: String::new(),
            remembered: Some(Vec::new()),
            directories: Vec::new(),
            revoked: Vec::new(),
            process: process::State::default(),
            retired: Vec::new(),
            fired: vec![0; Rule::COUNT],
            trail: VecDeque::new(),
            budget,
            dirty: Vec::new(),
            steps: 0,
            finished: None,
        }
    }

    fn fire(&mut self, rule: Rule) {
        self.fired[rule as usize] += 1;
        if self.trail.len() == 32 {
            self.trail.pop_front();
        }
        self.trail.push_back(rule);
    }

    fn stuck(&self, rule: Rule, monitor: Monitor, redex: String) -> Stuck {
        Stuck {
            rule,
            monitor,
            redex,
            trail: self.trail.iter().copied().collect(),
        }
    }

    fn no_rule(&self, rule: Rule, what: &str) -> Stuck {
        self.stuck(rule, Monitor::NoRule, what.to_string())
    }

    fn code(&self, id: u32) -> &Code {
        &self.program.code[id as usize]
    }

    fn body(&mut self, id: u32) -> Result<T, Stuck> {
        if self.code(id).body.is_none() {
            self.source
                .instantiate(self.program, id)
                .map_err(|reason| match reason {
                    Refusal::Outside(why) => self.stuck(Rule::EProgram, Monitor::Outside, why),
                    Refusal::Stuck(why) => self.stuck(Rule::EProgram, Monitor::NoRule, why),
                })?;
            self.consts
                .resize(self.program.consts.len(), Forced::Unforced);
        }
        self.code(id)
            .body
            .clone()
            .ok_or_else(|| self.no_rule(Rule::EProgram, "the requested instance has no body"))
    }

    fn start(&mut self) -> Stepped {
        self.fire(Rule::GMachine);
        self.frames.push(Frame::Main);
        let entry = self.program.entry;
        let site = self.code(entry).site;
        let mut root = Vec::new();
        if !self.code(entry).params.is_empty() {
            self.fire(Rule::ERoot);
            root.push(Slot::Val(Value::Capability(Capability::Root(Rc::clone(
                &self.program.root,
            )))));
        }
        self.enter(entry, None, root, Vec::new(), Vec::new(), site, false)
    }

    fn advance(&mut self) -> Result<(), Stop> {
        if self.steps >= self.budget.steps {
            return Err(Stop::Budget { steps: self.steps });
        }
        self.step()?;
        if let Some(stop) = self.stopped.take() {
            return Err(stop);
        }
        if self.budget.watch > 0 && self.steps.is_multiple_of(self.budget.watch) {
            self.count_owners()?;
        }
        Ok(())
    }

    /// One transition: a scheduling decision when no task is current, otherwise one rule of the current task.
    fn step(&mut self) -> Stepped {
        self.steps += 1;
        if self.current.is_none() {
            return self.schedule();
        }
        if let Some(site) = self.due.take() {
            self.fuel = SLICE;
            let atomic = self
                .frames
                .iter()
                .any(|frame| matches!(frame, Frame::Constant { .. } | Frame::ConstInit(_)));
            if !atomic && self.dirty.is_empty() {
                self.yield_now(site);
                return Ok(());
            }
        }
        match std::mem::replace(&mut self.control, Control::Idle) {
            Control::Eval(term) => self.eval(&term),
            Control::Value(value) => self.deliver(value),
            Control::Signal(signal) => self.propagate(signal),
            Control::Retry => self.retry(),
            Control::Idle => Err(self.no_rule(Rule::GMachine, "an idle machine")),
        }?;
        if self.current.is_some() {
            self.release_channels(self.here());
            self.release_directories();
        }
        Ok(())
    }

    /// `[R-SCHEDULE]`: one unit of fuel; at zero the task is descheduled at its next step, standing at `site`.
    fn tick(&mut self, site: Site) {
        self.fuel -= 1;
        if self.fuel == 0 {
            self.due = Some(site);
        }
    }

    /// A loop back-edge: one unit of fuel, and level-triggered cancellation is checked.
    fn back_edge(&mut self, site: Site) -> Option<tasks::Delivery> {
        self.tick(site);
        self.checkpoint(site)
    }

    fn failure(&mut self, kind: Kind, message: String, site: Site) -> Failure {
        self.fire(Rule::GSignal);
        Failure {
            kind,
            message: crate::prim::redacted(self.remembered.as_deref(), message),
            site,
            left: site,
            stack: self.stack.clone(),
            suppressed: Vec::new(),
        }
    }

    fn panic(&mut self, message: String, site: Site) {
        let failure = Box::new(self.failure(Kind::Panic, message, site));
        self.raise(failure);
    }

    fn fault(&mut self, fault: Fault, rule: Rule) -> Stepped {
        match fault {
            Fault::Panic(message, site) => {
                self.panic(message, site);
                Ok(())
            }
            Fault::Hole => Err(self.stuck(rule, Monitor::HoleRead, "a moved place".to_string())),
            Fault::Overwritten => Err(self.stuck(
                rule,
                Monitor::Overwritten,
                "an assignment over a live resource".to_string(),
            )),
            Fault::NoRule(what) => Err(self.no_rule(rule, what)),
        }
    }

    fn fresh_tag(&mut self) -> Tag {
        self.retired.push(false);
        Tag(self.retired.len() as u64 - 1)
    }

    fn revocable(&mut self, value: &Value) -> Outcome {
        let mut view = value.clone();
        let chain = match &mut view {
            Value::Capability(Capability::Directory { chain, .. }) => Some(chain),
            Value::Capability(Capability::Runner(runner)) => Some(&mut Rc::make_mut(runner).chain),
            Value::Capability(Capability::Net(handle)) => handle.chain_mut(),
            _ => None,
        };
        let Some(chain) = chain else {
            return Outcome::Undefined("a revocable view without a capability chain");
        };
        let mut ids = chain.to_vec();
        ids.push(self.revoked.len());
        *chain = ids.into();
        self.revoked.push(false);
        let revoker = Value::Datum(Rc::new(Datum {
            data: self.program.capabilities.revoker,
            ctor: 0,
            fields: vec![Value::Int(self.revoked.len() as i64)],
            tag: Some(self.fresh_tag()),
        }));
        crate::prim::done(Value::Tuple(Rc::new(vec![view, revoker])))
    }

    fn revoke(&mut self, datum: &Datum) -> Stepped {
        let (Some(tag), [Value::Int(id)]) = (datum.tag, datum.fields.as_slice()) else {
            return Err(self.no_rule(Rule::RClean, "a revoker without its owner or handle"));
        };
        self.retire(tag)?;
        let Some(revoked) = (*id as usize)
            .checked_sub(1)
            .and_then(|index| self.revoked.get_mut(index))
        else {
            return Err(self.no_rule(Rule::RClean, "an unknown revocation handle"));
        };
        if !std::mem::replace(revoked, true) {
            self.fire(Rule::PDriver);
            self.driver.revoke(*id);
        }
        Ok(())
    }

    fn is_revoked(&self, chain: &[usize]) -> bool {
        chain.iter().any(|&id| self.revoked[id])
    }

    fn retire(&mut self, tag: Tag) -> Stepped {
        let retired = &mut self.retired[tag.0 as usize];
        if *retired {
            return Err(self.stuck(
                Rule::RUnwind,
                Monitor::RetiredTwice(tag),
                "a retirement".to_string(),
            ));
        }
        *retired = true;
        Ok(())
    }

    fn act(&self) -> &Act {
        self.acts.last().expect("a running activation")
    }

    fn eval(&mut self, term: &T) -> Stepped {
        match &**term {
            Term::Value(value) => {
                self.fire(Rule::RLocal);
                self.control = Control::Value(value.clone());
            }
            Term::Read(place) => self.place(place, Vec::new(), Use::Read)?,
            Term::Move(place) => self.place(place, Vec::new(), Use::Move)?,
            Term::Tuple(items) | Term::List(items) => {
                if let Some(first) = items.first() {
                    self.context(Frame::Seq {
                        term: Rc::clone(term),
                        next: 1,
                        done: Vec::new(),
                    });
                    self.control = Control::Eval(Rc::clone(first));
                } else {
                    self.build(term, Vec::new());
                }
            }
            Term::Map(pairs, _) => {
                if let Some((first, _)) = pairs.first() {
                    self.context(Frame::Seq {
                        term: Rc::clone(term),
                        next: 1,
                        done: Vec::new(),
                    });
                    self.control = Control::Eval(Rc::clone(first));
                } else {
                    self.build(term, Vec::new());
                }
            }
            Term::Ctor(_, _, items) => {
                if let Some((_, first)) = items.first() {
                    self.context(Frame::Seq {
                        term: Rc::clone(term),
                        next: 1,
                        done: Vec::new(),
                    });
                    self.control = Control::Eval(Rc::clone(first));
                } else {
                    self.build(term, Vec::new());
                }
            }
            Term::Unary(op, operand, site) => {
                self.context(Frame::Unary(*op, *site));
                self.control = Control::Eval(Rc::clone(operand));
            }
            Term::Binary(_, left, _, _) => {
                self.context(Frame::BinaryLeft(Rc::clone(term)));
                self.control = Control::Eval(Rc::clone(left));
            }
            Term::Field(base, index, site) => {
                self.context(Frame::Field(*index, *site));
                self.control = Control::Eval(Rc::clone(base));
            }
            Term::Range(start, _, _) => {
                self.context(Frame::RangeStart(Rc::clone(term)));
                self.control = Control::Eval(Rc::clone(start));
            }
            Term::If(condition, _, _) => {
                self.context(Frame::If(Rc::clone(term)));
                self.control = Control::Eval(Rc::clone(condition));
            }
            Term::Match(scrutinee, _) => {
                self.context(Frame::Match(Rc::clone(term)));
                self.control = Control::Eval(Rc::clone(scrutinee));
            }
            Term::Block(_, _, site) => {
                self.frames.push(Frame::Scope(Scope {
                    declared: Vec::new(),
                    site: *site,
                    kind: ScopeKind::Block {
                        term: Rc::clone(term),
                        next: 0,
                    },
                }));
                self.next_statement()?;
            }
            Term::Closure(code, captures) => {
                let mut captured = Vec::with_capacity(captures.len());
                for capture in captures {
                    let shared = !capture.escaping;
                    if shared {
                        captured.push(self.cell_of(capture.from)?);
                        continue;
                    }
                    let fixed = self.fixed(capture.from, Vec::new());
                    let value = if capture.moved {
                        self.take(&fixed)
                    } else {
                        self.read(&fixed)
                    };
                    let value = match value {
                        Ok(value) => value,
                        Err(fault) => return self.fault(fault, Rule::RLocal),
                    };
                    if capture.cell {
                        self.cells.push(value);
                        captured.push(Captured::Cell(Loc::Cell(self.cells.len() - 1)));
                    } else {
                        captured.push(Captured::Value(value));
                    }
                }
                self.fire(Rule::RLocal);
                self.control = Control::Value(Value::Closure(Rc::new(Closure {
                    code: *code,
                    captures: captured,
                })));
            }
            Term::Call(..) | Term::Primitive(..) => {
                self.fire(Rule::RContext);
                self.next_argument(Args {
                    term: Rc::clone(term),
                    next: 0,
                    callee: None,
                    got: Vec::new(),
                    awaiting: Awaiting::Callee,
                })?;
            }
            Term::Return(value, site) => {
                self.context(Frame::ReturnValue(*site));
                self.control = Control::Eval(Rc::clone(value));
            }
            Term::Break(site) => {
                self.fire(Rule::RControl);
                self.control = Control::Signal(Signal::Break(*site));
            }
            Term::Continue(site) => {
                self.fire(Rule::RControl);
                self.control = Control::Signal(Signal::Continue(*site));
            }
            Term::Loop(kind, body, _) => {
                self.fire(Rule::RControl);
                match kind {
                    Loop::Iterate { iterable, .. } => {
                        self.frames.push(Frame::IterStart(Rc::clone(term)));
                        self.control = Control::Eval(Rc::clone(iterable));
                    }
                    Loop::Pretest(condition) => {
                        self.frames.push(Frame::WhileCond(Rc::clone(term)));
                        self.control = Control::Eval(Rc::clone(condition));
                    }
                    Loop::Infinite => {
                        self.frames.push(Frame::Forever(Rc::clone(term)));
                        self.control = Control::Eval(Rc::clone(body));
                    }
                }
            }
            Term::Const(id) => self.force(*id)?,
            Term::Inline(body, site) => {
                self.frames.push(Frame::Inline(*site));
                self.control = Control::Eval(Rc::clone(body));
            }
            Term::Spawn(thunk, site) => {
                self.context(Frame::Spawn(*site));
                self.control = Control::Eval(Rc::clone(thunk));
            }
            Term::Scope(body, site) => {
                let scope = self.open_scope(false);
                self.frames.push(Frame::ScopeBody(scope, *site));
                self.control = Control::Eval(Rc::clone(body));
            }
            Term::Supervise(policy, thunk, site) => {
                if let Some(policy) = policy {
                    self.context(Frame::SupervisePolicy(Rc::clone(term)));
                    self.control = Control::Eval(Rc::clone(policy));
                } else {
                    self.context(Frame::SuperviseThunk(0, *site));
                    self.control = Control::Eval(Rc::clone(thunk));
                }
            }
        }
        Ok(())
    }

    fn context(&mut self, frame: Frame) {
        self.fire(Rule::RContext);
        self.frames.push(frame);
    }

    /// `[R-LOCAL]`: a constructor whose children are values becomes a value; a resource gets its tag.
    fn build(&mut self, term: &T, done: Vec<Value>) {
        self.fire(Rule::RLocal);
        let value = match &**term {
            Term::Tuple(_) => Value::Tuple(Rc::new(done)),
            Term::List(_) => Value::List(Seq::from(done)),
            Term::Ctor(data, ctor, items) => {
                let mut fields = vec![Value::Hole; items.len()];
                for ((field, _), value) in items.iter().zip(done) {
                    fields[*field as usize] = value;
                }
                let tag = self.program.data[*data as usize]
                    .resource
                    .then(|| self.fresh_tag());
                Value::Datum(Rc::new(Datum {
                    data: *data,
                    ctor: *ctor,
                    fields,
                    tag,
                }))
            }
            Term::Map(_, site) => {
                let mut entries = Table::default();
                let mut displaced = Vec::new();
                let mut done = done.into_iter();
                while let (Some(key), Some(item)) = (done.next(), done.next()) {
                    displaced.extend(entries.insert(key, item));
                }
                let map = Value::Map(entries);
                self.fire(Rule::RMap);
                if displaced.iter().any(owns_leaf) {
                    self.fire(Rule::RDrop);
                    let mut plan = Vec::new();
                    for old in displaced.into_iter().rev() {
                        plan_of(old, &mut plan);
                    }
                    self.run_plan(plan, *site, Pending::Value(map));
                    return;
                }
                map
            }
            _ => unreachable!("only constructors build"),
        };
        self.control = Control::Value(value);
    }

    fn deliver(&mut self, value: Value) -> Stepped {
        let Some(frame) = self.frames.pop() else {
            return Err(self.no_rule(Rule::RContext, "a value with no context"));
        };
        match frame {
            Frame::Main | Frame::TaskRoot => {
                let root = matches!(frame, Frame::Main);
                let mut pending = Some(Pending::Value(value));
                if self.rejoin(&mut pending, root)
                    && let Some(Pending::Value(value)) = pending
                {
                    if root {
                        self.finish_value(&value);
                    } else {
                        self.finish_task(value);
                    }
                }
            }
            Frame::Spawn(site) => self.spawn(value, site)?,
            Frame::ScopeBody(scope, site) => {
                self.leave(scope, Pending::Value(value), site, false)?;
            }
            Frame::SupervisePolicy(term) => {
                let Term::Supervise(_, thunk, site) = &*term else {
                    unreachable!("a policy frame holds its supervise")
                };
                let limit = match &value {
                    Value::Datum(datum) => match datum.fields.first() {
                        Some(Value::Int(limit)) => u32::try_from(*limit).ok(),
                        _ => None,
                    },
                    _ => None,
                };
                let Some(limit) = limit else {
                    return Err(self.no_rule(Rule::RSupervise, "a policy that is no restart limit"));
                };
                self.context(Frame::SuperviseThunk(limit, *site));
                self.control = Control::Eval(Rc::clone(thunk));
            }
            Frame::SuperviseThunk(limit, site) => self.supervise(value, limit, site)?,
            Frame::Op(_) => {
                return Err(self.no_rule(Rule::GMachine, "a value for a parked operation"));
            }
            Frame::Seq {
                term,
                next,
                mut done,
            } => {
                done.push(value);
                let child = match &*term {
                    Term::Tuple(items) | Term::List(items) => items.get(next).map(Rc::clone),
                    Term::Ctor(_, _, items) => items.get(next).map(|(_, item)| Rc::clone(item)),
                    Term::Map(pairs, _) => pairs
                        .get(next / 2)
                        .map(|(key, value)| Rc::clone(if next % 2 == 0 { key } else { value })),
                    _ => None,
                };
                match child {
                    Some(child) => {
                        self.context(Frame::Seq {
                            term,
                            next: next + 1,
                            done,
                        });
                        self.control = Control::Eval(child);
                    }
                    None => self.build(&term, done),
                }
            }
            Frame::Unary(op, site) => match crate::prim::unary(op, &value) {
                Ok(value) => {
                    self.fire(Rule::PPure);
                    self.control = Control::Value(value);
                }
                Err(message) => self.panic(message, site),
            },
            Frame::BinaryLeft(term) => {
                let Term::Binary(_, _, right, _) = &*term else {
                    unreachable!("a binary frame holds its term")
                };
                let right = Rc::clone(right);
                self.context(Frame::BinaryRight(term, value));
                self.control = Control::Eval(right);
            }
            Frame::BinaryRight(term, left) => {
                let Term::Binary(op, _, _, site) = &*term else {
                    unreachable!("a binary frame holds its term")
                };
                match binary(self.program, *op, &left, &value) {
                    Ok(value) => {
                        self.fire(Rule::PPure);
                        self.control = Control::Value(value);
                    }
                    Err(message) => self.panic(message, *site),
                }
            }
            Frame::Field(index, site) => {
                let field = match &value {
                    Value::Datum(datum) => datum.fields.get(index as usize).cloned(),
                    Value::Tuple(items) => items.get(index as usize).cloned(),
                    _ => None,
                };
                let Some(field) = field else {
                    return Err(self.no_rule(Rule::RLocal, "a field of a value without it"));
                };
                self.fire(Rule::RLocal);
                self.control = Control::Value(field);
                drop(value);
                self.release_channels(site);
            }
            Frame::RangeStart(term) => {
                let Term::Range(_, end, _) = &*term else {
                    unreachable!("a range frame holds its term")
                };
                let end = Rc::clone(end);
                self.context(Frame::RangeEnd(term, value));
                self.control = Control::Eval(end);
            }
            Frame::RangeEnd(term, start) => {
                let Term::Range(_, _, inclusive) = &*term else {
                    unreachable!("a range frame holds its term")
                };
                self.fire(Rule::RLocal);
                let range = Value::datum(
                    self.program.range,
                    0,
                    vec![start, value, Value::Bool(*inclusive)],
                );
                self.control = Control::Value(range);
            }
            Frame::If(term) => {
                let Term::If(_, then, otherwise) = &*term else {
                    unreachable!("an if frame holds its term")
                };
                let Value::Bool(condition) = value else {
                    return Err(self.no_rule(Rule::RControl, "an if on a value that is no Bool"));
                };
                self.fire(Rule::RControl);
                self.control = Control::Eval(Rc::clone(if condition { then } else { otherwise }));
            }
            Frame::Match(term) => self.select(&term, 0, value)?,
            Frame::Guard {
                term,
                arm,
                scrutinee,
                matched,
            } => {
                let Value::Bool(holds) = value else {
                    return Err(self.no_rule(Rule::RControl, "a guard that is no Bool"));
                };
                if holds {
                    self.commit_arm(&term, arm, matched)?;
                } else {
                    let base = self.act().base;
                    for (_, slot) in matched.binds.keys() {
                        self.store[base + *slot as usize] = Slot::Empty;
                    }
                    self.select(&term, arm + 1, scrutinee)?;
                }
            }
            Frame::Scope(scope) => self.scope_value(scope, value)?,
            Frame::Bind { term, index } => {
                let Term::Block(statements, ..) = &*term else {
                    unreachable!("a binding frame holds its block")
                };
                let Stmt::Bind(pat, _, site) = &statements[index] else {
                    unreachable!("a binding frame names a binding")
                };
                self.bind(pat, &value, *site, Pending::Value(Value::unit()))?;
            }
            Frame::Assign(fixed, op, site) => {
                let value = match op {
                    Some((op, old)) => match binary(self.program, op, &old, &value) {
                        Ok(value) => value,
                        Err(message) => {
                            self.panic(message, site);
                            return Ok(());
                        }
                    },
                    None => value,
                };
                self.fire(Rule::RLocal);
                let mut displaced = Vec::new();
                if let Err(fault) = self.write(&fixed, value, &mut displaced) {
                    return self.fault(fault, Rule::RLocal);
                }
                self.unwind_values(displaced, site, Pending::Value(Value::unit()));
                self.release_channels(site);
            }
            Frame::Evaluate(site) => self.abandon(value, site, Pending::Value(Value::unit())),
            Frame::Place {
                place,
                mut done,
                then,
                site,
            } => {
                match (&place.path[done.len()], value) {
                    (Proj::Key(..), key) => done.push(Step::Key(key, site)),
                    (_, Value::Int(at)) => done.push(Step::Index(at, site)),
                    (_, Value::Datum(range)) if range.data == self.program.range => {
                        let (Value::Int(start), Value::Int(end), Value::Bool(inclusive)) =
                            (&range.fields[0], &range.fields[1], &range.fields[2])
                        else {
                            return Err(self.no_rule(Rule::GPlace, "a malformed range"));
                        };
                        done.push(Step::Range {
                            start: *start,
                            end: *end,
                            inclusive: *inclusive,
                            site,
                        });
                    }
                    _ => return Err(self.no_rule(Rule::GPlace, "an index that is no Int")),
                }
                self.place(&place, done, then)?;
            }
            Frame::Args(mut args) => {
                match args.awaiting {
                    Awaiting::Callee => args.callee = Some(value),
                    Awaiting::Value(param) => args.got.push((param, Got::Value(value))),
                    Awaiting::Temp(param) => args.got.push((param, Got::Temp(value))),
                    Awaiting::Loan(_) | Awaiting::Inout(..) => {
                        return Err(self.no_rule(Rule::RCall, "a value for a place argument"));
                    }
                }
                self.next_argument(args)?;
            }
            Frame::Return(ret) => self.returned(ret, value)?,
            Frame::Inline(_) => self.control = Control::Value(value),
            Frame::ReturnValue(site) => {
                self.fire(Rule::RControl);
                self.control = Control::Signal(Signal::Return(value, site));
            }
            Frame::IterStart(term) => {
                let iter = match value {
                    Value::List(items) | Value::Deque(items) => Iter::List { items, next: 0 },
                    Value::Set(members) => Iter::List {
                        items: members.keys().cloned().collect(),
                        next: 0,
                    },
                    Value::Bytes(octets) => Iter::List {
                        items: octets
                            .iter()
                            .map(|octet| Value::Fixed(Width::U8, i128::from(*octet)))
                            .collect(),
                        next: 0,
                    },
                    Value::Map(entries) => Iter::List {
                        items: entries
                            .iter()
                            .map(|(key, item)| {
                                Value::Tuple(Rc::new(vec![key.clone(), item.clone()]))
                            })
                            .collect(),
                        next: 0,
                    },
                    Value::Datum(datum) if datum.data == self.program.range => {
                        let (Value::Int(start), Value::Int(end), Value::Bool(inclusive)) =
                            (&datum.fields[0], &datum.fields[1], &datum.fields[2])
                        else {
                            return Err(self.no_rule(Rule::RControl, "a malformed range"));
                        };
                        Iter::Range {
                            next: *start,
                            end: *end,
                            inclusive: *inclusive,
                        }
                    }
                    Value::Datum(datum) if Some(datum.data) == self.program.stride => {
                        let Some(Value::Datum(range)) = datum.fields.first() else {
                            return Err(self.no_rule(Rule::RControl, "a malformed stride"));
                        };
                        let (Value::Int(start), Value::Int(end), Value::Bool(inclusive)) =
                            (&range.fields[0], &range.fields[1], &range.fields[2])
                        else {
                            return Err(self.no_rule(Rule::RControl, "a malformed range"));
                        };
                        match (*inclusive, start.cmp(end)) {
                            (true, Ordering::Less | Ordering::Equal) => Iter::Down {
                                next: *end,
                                last: *start,
                            },
                            (false, Ordering::Less) => Iter::Down {
                                next: end - 1,
                                last: *start,
                            },
                            _ => Iter::Done,
                        }
                    }
                    _ => return Err(self.no_rule(Rule::RControl, "an iteration of no iterable")),
                };
                self.pass(&term, iter)?;
            }
            Frame::Iterate(term, iter) => {
                let site = loop_site(&term);
                if let Some(delivery) = self.back_edge(site) {
                    self.frames.push(Frame::Iterate(term, iter));
                    self.stop(delivery, Vec::new(), site);
                    return Ok(());
                }
                self.pass(&term, iter)?;
            }
            Frame::WhileCond(term) => {
                let Value::Bool(holds) = value else {
                    return Err(self.no_rule(Rule::RControl, "a loop condition that is no Bool"));
                };
                self.fire(Rule::RControl);
                if holds {
                    let Term::Loop(_, body, _) = &*term else {
                        unreachable!("a loop frame holds its loop")
                    };
                    let body = Rc::clone(body);
                    self.frames.push(Frame::WhileBody(term));
                    self.control = Control::Eval(body);
                } else {
                    self.control = Control::Value(Value::unit());
                }
            }
            Frame::WhileBody(term) => {
                let site = loop_site(&term);
                if let Some(delivery) = self.back_edge(site) {
                    self.stop(delivery, Vec::new(), site);
                    return Ok(());
                }
                self.fire(Rule::RControl);
                let Term::Loop(Loop::Pretest(condition), ..) = &*term else {
                    unreachable!("a loop frame holds its loop")
                };
                let condition = Rc::clone(condition);
                self.frames.push(Frame::WhileCond(term));
                self.control = Control::Eval(condition);
            }
            Frame::Forever(term) => {
                let site = loop_site(&term);
                if let Some(delivery) = self.back_edge(site) {
                    self.stop(delivery, Vec::new(), site);
                    return Ok(());
                }
                self.fire(Rule::RControl);
                let Term::Loop(_, body, _) = &*term else {
                    unreachable!("a loop frame holds its loop")
                };
                let body = Rc::clone(body);
                self.frames.push(Frame::Forever(term));
                self.control = Control::Eval(body);
            }
            Frame::Clean(clean) => self.next_entry(clean)?,
            Frame::Constant { id, dep } => self.constant(id, dep)?,
            Frame::ConstInit(id) => {
                let act = self.acts.pop().expect("a constant's activation");
                self.store.truncate(act.base);
                self.fire(Rule::RConst);
                self.consts[id as usize] = Forced::Value(value.clone());
                self.control = Control::Value(value);
            }
        }
        Ok(())
    }

    fn propagate(&mut self, mut signal: Signal) -> Stepped {
        let Some(frame) = self.frames.pop() else {
            return Err(self.no_rule(Rule::RUnwind, "a signal with no context"));
        };
        match frame {
            Frame::Main | Frame::TaskRoot => {
                let root = matches!(frame, Frame::Main);
                let mut pending = Some(Pending::Signal(signal));
                if self.rejoin(&mut pending, root)
                    && let Some(Pending::Signal(signal)) = pending
                {
                    match (root, signal) {
                        (true, Signal::Fail(failure)) => self.root_failed(failure),
                        (true, _) => {
                            return Err(self.no_rule(Rule::RMain, "a signal that leaves main"));
                        }
                        (false, signal) => self.task_failed(signal)?,
                    }
                }
            }
            Frame::ScopeBody(scope, site) => {
                self.leave(scope, Pending::Signal(signal), site, false)?;
            }
            Frame::Op(_) => {
                return Err(self.no_rule(Rule::GMachine, "a signal for a parked operation"));
            }
            Frame::Scope(scope) => self.leave_scope(&scope, Pending::Signal(signal))?,
            Frame::Return(ret) => match signal {
                Signal::Return(value, _) => self.returned(ret, value)?,
                Signal::Fail(failure) => self.failed(ret, failure),
                Signal::Break(_) | Signal::Continue(_) => {
                    return Err(self.no_rule(Rule::RCall, "a break that leaves its function"));
                }
            },
            frame @ (Frame::WhileBody(_) | Frame::Forever(_)) => match signal {
                Signal::Break(_) => {
                    self.fire(Rule::RControl);
                    self.control = Control::Value(Value::unit());
                }
                Signal::Continue(_) => {
                    self.frames.push(frame);
                    self.control = Control::Value(Value::unit());
                }
                signal => self.control = Control::Signal(signal),
            },
            Frame::Iterate(term, iter) => match signal {
                Signal::Break(site) => {
                    self.fire(Rule::RControl);
                    self.unwind_values(remainder(iter), site, Pending::Value(Value::unit()));
                }
                Signal::Continue(_) => {
                    self.frames.push(Frame::Iterate(term, iter));
                    self.control = Control::Value(Value::unit());
                }
                signal => self.unwind_held(remainder(iter), signal),
            },
            Frame::Clean(clean) => self.entry_failed(clean, signal)?,
            Frame::ConstInit(id) => {
                let act = self.acts.pop().expect("a constant's activation");
                self.store.truncate(act.base);
                self.constant_failed(id, signal);
            }
            Frame::Constant { id, .. } => self.constant_failed(id, signal),
            Frame::Inline(site) => {
                if let Signal::Fail(failure) = &mut signal {
                    failure.left = site;
                }
                self.control = Control::Signal(signal);
            }
            Frame::Seq { done, .. } => self.unwind_held(done, signal),
            Frame::BinaryRight(_, held) | Frame::RangeEnd(_, held) => {
                self.unwind_held(vec![held], signal);
            }
            Frame::Guard {
                scrutinee, matched, ..
            } => {
                let base = self.act().base;
                for (_, slot) in matched.binds.keys() {
                    self.store[base + *slot as usize] = Slot::Empty;
                }
                self.unwind_held(vec![scrutinee], signal);
            }
            Frame::Args(args) => {
                let held = args
                    .got
                    .into_iter()
                    .filter_map(|(_, got)| match got {
                        Got::Value(value) | Got::Temp(value) => Some(value),
                        Got::Loan(_) | Got::Inout(..) => None,
                    })
                    .collect();
                self.unwind_held(held, signal);
            }
            Frame::IterStart(_)
            | Frame::WhileCond(_)
            | Frame::Unary(..)
            | Frame::BinaryLeft(_)
            | Frame::Field(..)
            | Frame::RangeStart(_)
            | Frame::If(_)
            | Frame::Match(_)
            | Frame::Bind { .. }
            | Frame::Assign(..)
            | Frame::Evaluate(_)
            | Frame::Place { .. }
            | Frame::Spawn(_)
            | Frame::SupervisePolicy(_)
            | Frame::SuperviseThunk(..)
            | Frame::ReturnValue(_) => self.control = Control::Signal(signal),
        }
        Ok(())
    }

    fn unwind_held(&mut self, held: Vec<Value>, signal: Signal) {
        self.unwind_values(held, signal.site(), Pending::Signal(signal));
    }

    /// The owners a frame holds, newest first, under `[R-UNWIND]` for a failure and `[R-CLEAN]` otherwise.
    fn unwind_values(&mut self, held: Vec<Value>, site: Site, pending: Pending) {
        let mut plan = Vec::new();
        for value in held.into_iter().rev() {
            plan_of(value, &mut plan);
        }
        if !plan.is_empty() {
            self.fire(match pending {
                Pending::Signal(Signal::Fail(_)) => Rule::RUnwind,
                _ => Rule::RClean,
            });
        }
        self.run_plan(plan, site, pending);
    }

    fn run_plan(&mut self, plan: Vec<Entry>, site: Site, pending: Pending) {
        let site = match &pending {
            Pending::Signal(signal) => signal.site(),
            Pending::Value(_) | Pending::Eval(_) => site,
        };
        let mode = match pending {
            Pending::Signal(Signal::Fail(failure)) => CleanMode::Unwind(failure),
            pending => CleanMode::Normal(pending),
        };
        if plan.is_empty() {
            self.resume(mode);
            return;
        }
        let floor = self.open_scopes();
        self.frames.push(Frame::Clean(Clean {
            plan: plan.into(),
            site,
            mode,
            floor,
        }));
        self.control = Control::Value(Value::unit());
    }

    fn resume(&mut self, mode: CleanMode) {
        self.control = match mode {
            CleanMode::Normal(Pending::Value(value)) => Control::Value(value),
            CleanMode::Normal(Pending::Eval(term)) => Control::Eval(term),
            CleanMode::Normal(Pending::Signal(signal)) => Control::Signal(signal),
            CleanMode::Unwind(failure) => Control::Signal(Signal::Fail(failure)),
        };
    }

    /// `[R-DROP]`: an abandoned value's owner is cleared first, then its plan runs.
    fn abandon(&mut self, value: Value, site: Site, pending: Pending) {
        let mut plan = Vec::new();
        plan_of(value, &mut plan);
        if plan.is_empty() {
            self.resume(CleanMode::Normal(pending));
        } else {
            self.fire(Rule::RDrop);
            self.run_plan(plan, site, pending);
        }
    }

    /// The next entry of a running plan: `Close[d](v)` with the exempt admission of `[R-CALL]`.
    fn next_entry(&mut self, mut clean: Clean) -> Stepped {
        let leaf = match clean.plan.pop_front() {
            None => {
                self.finish_cleanup(clean.mode, clean.site);
                return Ok(());
            }
            Some(Entry::Release(reached)) => {
                self.fire(Rule::RClean);
                drop(reached);
                self.frames.push(Frame::Clean(clean));
                self.control = Control::Value(Value::unit());
                return Ok(());
            }
            Some(Entry::Close(leaf)) => leaf,
        };
        let Value::Datum(datum) = &leaf else {
            return Err(self.no_rule(Rule::RClean, "a plan entry that is no resource"));
        };
        let Some(close) = self.program.data[datum.data as usize].close else {
            return Err(self.no_rule(Rule::RClean, "a resource without its close"));
        };
        let site = clean.site;
        self.frames.push(Frame::Clean(clean));
        match close {
            Closer::Function(code) => {
                return self.enter(
                    code,
                    None,
                    vec![Slot::Val(leaf)],
                    Vec::new(),
                    Vec::new(),
                    site,
                    true,
                );
            }
            Closer::Process => self.close_process(datum)?,
            Closer::Net => self.close_net(datum)?,
            Closer::File => self.close_file(datum)?,
            Closer::Revoker => self.revoke(datum)?,
        }
        self.fire(Rule::RClean);
        self.control = Control::Value(Value::unit());
        Ok(())
    }

    /// A plan entry failed: under unwind it is suppressed on the primary and the plan goes on; on a
    /// normal exit it becomes the primary and what the exit carried is cleaned first.
    fn entry_failed(&mut self, mut clean: Clean, signal: Signal) -> Stepped {
        let Signal::Fail(failure) = signal else {
            return Err(self.no_rule(Rule::RClean, "a close that breaks out of its plan"));
        };
        self.fire(Rule::RUnwind);
        clean.mode = match clean.mode {
            CleanMode::Unwind(mut primary) => {
                primary.suppress(*failure);
                CleanMode::Unwind(primary)
            }
            CleanMode::Normal(pending) => {
                let carried = match pending {
                    Pending::Value(value) | Pending::Signal(Signal::Return(value, _)) => {
                        Some(value)
                    }
                    Pending::Eval(_) | Pending::Signal(_) => None,
                };
                if let Some(value) = carried {
                    let mut plan = Vec::new();
                    plan_of(value, &mut plan);
                    clean.plan.extend(plan);
                }
                self.raised(&failure);
                CleanMode::Unwind(failure)
            }
        };
        self.next_entry(clean)
    }

    fn scope_value(&mut self, scope: Scope, value: Value) -> Stepped {
        if let ScopeKind::Block { .. } = scope.kind {
            self.frames.push(Frame::Scope(scope));
            return self.next_statement();
        }
        self.leave_scope(&scope, Pending::Value(value))
    }

    fn next_statement(&mut self) -> Stepped {
        let Some(Frame::Scope(Scope {
            kind: ScopeKind::Block { term, next },
            ..
        })) = self.frames.last_mut()
        else {
            unreachable!("a statement runs in its block")
        };
        let term = Rc::clone(term);
        let Term::Block(statements, tail, _) = &*term else {
            unreachable!("a block scope holds its block")
        };
        let index = *next;
        *next += 1;
        let Some(statement) = statements.get(index) else {
            let Some(Frame::Scope(scope)) = self.frames.last_mut() else {
                unreachable!("a statement runs in its block")
            };
            scope.kind = ScopeKind::Body;
            self.control = Control::Eval(Rc::clone(tail));
            return Ok(());
        };
        match statement {
            Stmt::Bind(_, init, _) => {
                self.frames.push(Frame::Bind {
                    term: Rc::clone(&term),
                    index,
                });
                self.control = Control::Eval(Rc::clone(init));
            }
            Stmt::Assign(place, op, value, site) => {
                self.place(place, Vec::new(), Use::Assign(*op, Rc::clone(value), *site))?;
            }
            Stmt::Evaluate(value, site) => {
                self.frames.push(Frame::Evaluate(*site));
                self.control = Control::Eval(Rc::clone(value));
            }
        }
        Ok(())
    }

    fn fixed(&self, root: Root, path: Vec<Step>) -> Fixed {
        let act = self.act();
        let base = match root {
            Root::Local(slot) => Base::Loc(Loc::Store(act.base + slot as usize)),
            Root::Capture(index) => {
                let closure = act
                    .closure
                    .as_ref()
                    .expect("a capture names a closure's own");
                match &closure.captures[index as usize] {
                    Captured::Cell(loc) => Base::Loc(*loc),
                    Captured::Value(_) => Base::Captured(self.acts.len() - 1, index as usize),
                }
            }
        };
        Fixed { base, path }
    }

    /// A nonescaping closure shares its creator's location; a capture the creator holds by copy is copied again.
    fn cell_of(&mut self, root: Root) -> Result<Captured, Stuck> {
        let fixed = self.fixed(root, Vec::new());
        match fixed.base {
            Base::Loc(loc) => Ok(Captured::Cell(loc)),
            Base::Captured(..) => match self.read(&fixed) {
                Ok(value) => Ok(Captured::Value(value)),
                Err(_) => Err(self.no_rule(Rule::RLocal, "a capture of an unbound name")),
            },
        }
    }

    /// `[G-PLACE]`: index expressions are evaluated, left to right, before the place forms.
    fn place(&mut self, place: &Rc<Place>, mut done: Vec<Step>, then: Use) -> Stepped {
        while let Some(proj) = place.path.get(done.len()) {
            match proj {
                Proj::Field(index) => done.push(Step::Field(*index)),
                Proj::Index(index, site) | Proj::Key(index, site) => {
                    let index = Rc::clone(index);
                    self.context(Frame::Place {
                        place: Rc::clone(place),
                        done,
                        then,
                        site: *site,
                    });
                    self.control = Control::Eval(index);
                    return Ok(());
                }
            }
        }
        self.fire(Rule::GPlace);
        let fixed = self.fixed(place.root, done);
        match then {
            Use::Read => match self.read(&fixed) {
                Ok(value) => {
                    self.fire(Rule::RLocal);
                    self.control = Control::Value(value);
                }
                Err(fault) => return self.fault(fault, Rule::RLocal),
            },
            Use::Move => match self.take(&fixed) {
                Ok(value) => {
                    self.fire(Rule::RLocal);
                    self.control = Control::Value(value);
                }
                Err(fault) => return self.fault(fault, Rule::RLocal),
            },
            Use::Assign(op, value, site) => {
                let op = match op {
                    Some(op) => match self.present(&fixed) {
                        Ok(old) => Some((op, old)),
                        Err(fault) => return self.fault(fault, Rule::RLocal),
                    },
                    None => None,
                };
                self.frames.push(Frame::Assign(fixed, op, site));
                self.control = Control::Eval(value);
            }
            Use::Arg => {
                let Some(Frame::Args(mut args)) = self.frames.pop() else {
                    return Err(self.no_rule(Rule::RCall, "a place argument outside a call"));
                };
                let got = match args.awaiting {
                    Awaiting::Loan(param) => (param, Got::Loan(fixed)),
                    Awaiting::Inout(param, copy) => (param, Got::Inout(fixed, copy)),
                    Awaiting::Callee | Awaiting::Value(_) | Awaiting::Temp(_) => {
                        return Err(self.no_rule(Rule::RCall, "a place for a value argument"));
                    }
                };
                args.got.push(got);
                return self.next_argument(args);
            }
        }
        Ok(())
    }

    fn base(&self, base: &Base) -> Result<&Value, Fault> {
        match base {
            Base::Loc(Loc::Store(at)) => match &self.store[*at] {
                Slot::Val(value) | Slot::Loan(value) => Ok(value),
                Slot::Empty => Err(Fault::NoRule("a read of a slot never bound")),
            },
            Base::Loc(Loc::Cell(at)) => Ok(&self.cells[*at]),
            Base::Captured(act, index) => {
                let closure = self.acts[*act]
                    .closure
                    .as_ref()
                    .expect("a capture names a closure's own");
                match &closure.captures[*index] {
                    Captured::Value(value) => Ok(value),
                    Captured::Cell(_) => Err(Fault::NoRule("a copied capture that is a cell")),
                }
            }
        }
    }

    fn read(&mut self, fixed: &Fixed) -> Result<Value, Fault> {
        let mut current = self.base(&fixed.base)?;
        let Some((last, path)) = fixed.path.split_last() else {
            return if current.is_hole() {
                Err(Fault::Hole)
            } else {
                Ok(current.clone())
            };
        };
        for step in path {
            current = project(current, step)?;
        }
        match (last, current) {
            (Step::Index(at, site), Value::Bytes(octets)) => {
                let byte = usize::try_from(*at)
                    .ok()
                    .and_then(|at| octets.get(at))
                    .map(|octet| Value::Fixed(Width::U8, i128::from(*octet)))
                    .ok_or_else(|| Fault::Panic(index_outside(*at, octets.len()), *site))?;
                self.fire(Rule::PBytes);
                return Ok(byte);
            }
            (range @ Step::Range { .. }, Value::Bytes(octets)) => {
                let (from, to) = selected(range, octets.len())?;
                let window = Value::Bytes(Rc::new(octets[from..to].to_vec()));
                self.fire(Rule::PBytes);
                return Ok(window);
            }
            (range @ Step::Range { .. }, Value::List(items)) => {
                let (from, to) = selected(range, items.len())?;
                let window = Value::List(items.slice(from, to));
                self.fire(Rule::PBytes);
                return Ok(window);
            }
            _ => {}
        }
        if let (Step::Key(key, _), Value::Map(entries)) = (last, current) {
            return Ok(match entries.get(key).cloned() {
                Some(item) => Value::datum(self.program.option, 0, vec![item]),
                None => Value::datum(self.program.option, 1, Vec::new()),
            });
        }
        current = project(current, last)?;
        if current.is_hole() {
            return Err(Fault::Hole);
        }
        Ok(current.clone())
    }

    /// The value at a place, every step required to be present: what a call takes, copies or lends.
    fn present(&mut self, fixed: &Fixed) -> Result<Value, Fault> {
        if let Some(Step::Range { .. }) = fixed.path.last() {
            return self.read(fixed);
        }
        let mut current = self.base(&fixed.base)?;
        for step in &fixed.path {
            current = project(current, step)?;
        }
        if current.is_hole() {
            return Err(Fault::Hole);
        }
        Ok(current.clone())
    }

    fn at_mut(&mut self, fixed: &Fixed) -> Result<&mut Value, Fault> {
        let mut current = match &fixed.base {
            Base::Loc(Loc::Store(at)) => match &mut self.store[*at] {
                Slot::Val(value) => value,
                Slot::Loan(_) => return Err(Fault::NoRule("a write through a read parameter")),
                Slot::Empty => return Err(Fault::NoRule("a write to a slot never bound")),
            },
            Base::Loc(Loc::Cell(at)) => &mut self.cells[*at],
            Base::Captured(..) => return Err(Fault::NoRule("a write to a copied capture")),
        };
        for step in &fixed.path {
            current = project_mut(current, step)?;
        }
        Ok(current)
    }

    /// `move(p)` takes the value and leaves the hole; so does a taken `inout` place.
    fn take(&mut self, fixed: &Fixed) -> Result<Value, Fault> {
        let place = self.at_mut(fixed)?;
        if place.is_hole() {
            return Err(Fault::Hole);
        }
        Ok(std::mem::replace(place, Value::Hole))
    }

    fn write(
        &mut self,
        fixed: &Fixed,
        value: Value,
        displaced: &mut Vec<Value>,
    ) -> Result<(), Fault> {
        let mut release = |old: Value| {
            if owns_leaf(&old) {
                return Err(Fault::Overwritten);
            }
            if old.holds() {
                displaced.push(old);
            }
            Ok(())
        };
        if let Some((last @ (Step::Index(..) | Step::Range { .. }), path)) = fixed.path.split_last()
        {
            let prefix = Fixed {
                base: fixed.base.clone(),
                path: path.to_vec(),
            };
            if let Value::Bytes(octets) = self.at_mut(&prefix)? {
                let octets = Rc::make_mut(octets);
                match (last, value) {
                    (Step::Index(at, site), Value::Fixed(_, octet)) => {
                        let len = octets.len();
                        let at = usize::try_from(*at)
                            .ok()
                            .filter(|index| *index < len)
                            .ok_or_else(|| Fault::Panic(index_outside(*at, len), *site))?;
                        octets[at] = u8::try_from(octet)
                            .map_err(|_| Fault::NoRule("an octet outside 0..=255"))?;
                    }
                    (range @ Step::Range { .. }, Value::Bytes(more)) => {
                        let (from, to) = selected(range, octets.len())?;
                        octets.splice(from..to, more.iter().copied());
                    }
                    _ => return Err(Fault::NoRule("a write of no octets into Bytes")),
                }
                return Ok(());
            }
            if let Value::List(items) = self.at_mut(&prefix)?
                && let Step::Range { .. } = last
            {
                let Value::List(more) = value else {
                    return Err(Fault::NoRule("a write of no list into a list's range"));
                };
                let (from, to) = selected(last, items.len())?;
                return release(Value::List(items.splice(from, to, more)));
            }
        }
        if let Some((Step::Key(key, _), path)) = fixed.path.split_last() {
            let prefix = Fixed {
                base: fixed.base.clone(),
                path: path.to_vec(),
            };
            let Value::Map(entries) = self.at_mut(&prefix)? else {
                return Err(Fault::NoRule("a key of a value that is no map"));
            };
            return entries.insert(key.clone(), value).map_or(Ok(()), release);
        }
        let place = self.at_mut(fixed)?;
        release(std::mem::replace(place, value))
    }

    fn next_argument(&mut self, mut args: Args) -> Stepped {
        let term = Rc::clone(&args.term);
        let (callee, list) = match &*term {
            Term::Call(callee, list, _) => (Some(callee), list),
            Term::Primitive(_, list, _) => (None, list),
            _ => unreachable!("arguments belong to a call"),
        };
        if let (Some(Callee::Value(callee)), None) = (callee, &args.callee) {
            args.awaiting = Awaiting::Callee;
            self.frames.push(Frame::Args(args));
            self.control = Control::Eval(Rc::clone(callee));
            return Ok(());
        }
        let Some(arg) = list.get(args.next) else {
            return self.invoke(args);
        };
        args.next += 1;
        match &arg.kind {
            ArgKind::Value(value) | ArgKind::OwnedRead(value) => {
                args.awaiting = if matches!(arg.kind, ArgKind::Value(_)) {
                    Awaiting::Value(arg.param)
                } else {
                    Awaiting::Temp(arg.param)
                };
                self.frames.push(Frame::Args(args));
                self.control = Control::Eval(Rc::clone(value));
            }
            ArgKind::Loan(place) | ArgKind::Inout(place, _) => {
                args.awaiting = match arg.kind {
                    ArgKind::Inout(_, copy) => Awaiting::Inout(arg.param, copy),
                    _ => Awaiting::Loan(arg.param),
                };
                self.frames.push(Frame::Args(args));
                self.place(place, Vec::new(), Use::Arg)?;
            }
        }
        Ok(())
    }

    /// `[R-CALL]` once the callee and every argument are values and the place indices are fixed.
    fn invoke(&mut self, args: Args) -> Stepped {
        let term = Rc::clone(&args.term);
        let site = match &*term {
            Term::Call(_, _, site) | Term::Primitive(_, _, site) => *site,
            _ => unreachable!("arguments belong to a call"),
        };
        if matches!(&*term, Term::Call(..))
            && let Some(delivery) = self.checkpoint(site)
        {
            self.frames.push(Frame::Args(args));
            self.stop(delivery, Vec::new(), site);
            return Ok(());
        }
        let invalid = args.got.iter().find_map(|(_, got)| match got {
            Got::Inout(fixed, _) | Got::Loan(fixed) => self.present(fixed).err(),
            Got::Value(_) | Got::Temp(_) => None,
        });
        if let Some(fault) = invalid {
            self.frames.push(Frame::Args(args));
            return self.fault(fault, Rule::RCall);
        }
        let mut params = Vec::with_capacity(args.got.len());
        let mut temps = Vec::new();
        let mut writeback = Vec::new();
        let primitive = matches!(&*term, Term::Primitive(..));
        for (param, got) in args.got {
            let slot = match got {
                Got::Value(value) => Slot::Val(value),
                Got::Temp(value) => {
                    temps.push(value.clone());
                    Slot::Loan(value)
                }
                Got::Loan(fixed) => match self.present(&fixed) {
                    Ok(value) => Slot::Loan(value),
                    Err(fault) => return self.fault(fault, Rule::RCall),
                },
                // A primitive is one step, so taking a `Copy` place and putting it back if the step
                // fails is the copy step 1 makes, without sharing the value the primitive writes.
                Got::Inout(fixed, copy) => {
                    let ranged = matches!(fixed.path.last(), Some(Step::Range { .. }));
                    let value = if copy && (!primitive || ranged) {
                        self.present(&fixed)
                    } else {
                        self.take(&fixed)
                    };
                    match value {
                        Ok(value) => {
                            writeback.push((fixed, param, copy));
                            Slot::Val(value)
                        }
                        Err(fault) => return self.fault(fault, Rule::RCall),
                    }
                }
            };
            params.push((param, slot));
        }
        params.sort_by_key(|(param, _)| *param);
        writeback.sort_by_key(|(_, param, _)| *param);
        match &*term {
            Term::Primitive(prim, ..) => {
                let values = params
                    .into_iter()
                    .map(|(_, slot)| match slot {
                        Slot::Val(value) | Slot::Loan(value) => value,
                        Slot::Empty => Value::Hole,
                    })
                    .collect();
                let writeback = writeback
                    .into_iter()
                    .map(|(fixed, _, copy)| (fixed, copy))
                    .collect();
                self.primitive(*prim, values, writeback, temps, site)?;
                self.release_channels(site);
                Ok(())
            }
            Term::Call(callee, ..) => {
                let (code, closure) = match (callee, args.callee) {
                    (Callee::Fn(code), _) => (*code, None),
                    (Callee::Value(_), Some(Value::Fn(code))) => (code, None),
                    (Callee::Value(_), Some(Value::Closure(closure))) => {
                        (closure.code, Some(closure))
                    }
                    (Callee::Value(_), _) => {
                        return Err(
                            self.no_rule(Rule::RCall, "a call of a value that is no function")
                        );
                    }
                };
                let slots = params.into_iter().map(|(_, slot)| slot).collect();
                let target = self.code(code);
                let writeback = writeback
                    .into_iter()
                    .map(|(fixed, param, _)| (fixed, target.params[param as usize].slot))
                    .collect();
                self.enter(code, closure, slots, writeback, temps, site, false)
            }
            _ => unreachable!("arguments belong to a call"),
        }
    }

    /// `[R-CALL]` steps 2 and 3: the frame, its permit under admission, and the body.
    #[expect(
        clippy::too_many_arguments,
        reason = "one call boundary, built in one step"
    )]
    fn enter(
        &mut self,
        code: u32,
        closure: Option<Rc<Closure>>,
        args: Vec<Slot>,
        writeback: Vec<(Fixed, u32)>,
        temps: Vec<Value>,
        site: Site,
        exempt: bool,
    ) -> Stepped {
        let admitted = exempt || self.calls < self.input.limit;
        let body = if admitted {
            Some(self.body(code)?)
        } else {
            None
        };
        let target = &self.program.code[code as usize];
        let entry = target.site;
        let base = self.store.len();
        self.store.resize(base + target.slots as usize, Slot::Empty);
        let mut declared = Vec::new();
        let mut inout = Vec::new();
        for (param, slot) in target.params.iter().zip(args) {
            if param.mode != Mode::Read {
                declared.push(param.slot);
            }
            if param.mode == Mode::Inout {
                inout.push(param.slot);
            }
            self.store[base + param.slot as usize] = slot;
        }
        self.acts.push(Act { base, closure });
        self.stack.push((Rc::clone(&target.name), site));
        self.frames.push(Frame::Return(Return {
            writeback,
            temps,
            permit: admitted && !exempt,
            root: false,
        }));
        self.frames.push(Frame::Scope(Scope {
            declared,
            site: target.end,
            kind: ScopeKind::Entry {
                inout,
                retiring: target.retiring.filter(|_| admitted),
            },
        }));
        self.fire(Rule::RCall);
        if let Some(body) = body {
            if !exempt {
                self.calls += 1;
            }
            self.tick(entry);
            self.control = Control::Eval(body);
        } else {
            let kind = Kind::Limit {
                limit: self.input.limit,
                attempted: u64::from(self.calls) + 1,
            };
            let mut failure = Box::new(self.failure(kind, String::new(), site));
            failure.left = entry;
            self.raise(failure);
        }
        Ok(())
    }

    /// `[R-CALL]` step 4: write back left to right, retire the permit, then the read temporaries.
    fn returned(&mut self, ret: Return, value: Value) -> Stepped {
        let act = self.acts.pop().expect("a callee's activation");
        let mut written = Vec::with_capacity(ret.writeback.len());
        for (fixed, slot) in ret.writeback {
            match std::mem::replace(&mut self.store[act.base + slot as usize], Slot::Empty) {
                Slot::Val(value) => written.push((fixed, value)),
                Slot::Empty | Slot::Loan(_) => {
                    return Err(self.no_rule(Rule::RCall, "an inout parameter with no value"));
                }
            }
        }
        self.store.truncate(act.base);
        let mut held = ret.temps;
        for (fixed, value) in written {
            if let Err(fault) = self.write(&fixed, value, &mut held) {
                return self.fault(fault, Rule::RCall);
            }
        }
        if ret.permit {
            self.calls -= 1;
        }
        let site = self.leave_frame(ret.root);
        self.fire(Rule::RCall);
        self.unwind_values(held, site, Pending::Value(value));
        drop(act);
        self.release_channels(site);
        Ok(())
    }

    fn leave_frame(&mut self, root: bool) -> Site {
        if root {
            return self.stack.last().map_or(Site(0), |(_, site)| *site);
        }
        self.stack.pop().map_or(Site(0), |(_, site)| site)
    }

    /// `[R-CALL]` step 6: nothing is written back; the callee's own cleanup has already run.
    fn failed(&mut self, ret: Return, mut failure: Box<Failure>) {
        let act = self.acts.pop().expect("a callee's activation");
        self.store.truncate(act.base);
        if ret.permit {
            self.calls -= 1;
        }
        let site = self.leave_frame(ret.root);
        failure.left = site;
        self.fire(Rule::RCall);
        self.unwind_values(ret.temps, site, Pending::Signal(Signal::Fail(failure)));
    }

    fn primitive(
        &mut self,
        prim: Prim,
        values: Vec<Value>,
        writeback: Vec<(Fixed, bool)>,
        temps: Vec<Value>,
        site: Site,
    ) -> Stepped {
        self.fire(crate::prim::rule(prim));
        if let Prim::Through(call) = prim {
            self.fire(crate::prim::rule(call.ambient()));
        }
        if tasks::concurrent(prim) {
            return self.concurrent(prim, values, temps, site);
        }
        if tasks::waits(prim) {
            return self.start_host(HostCall {
                prim,
                values,
                writeback,
                temps,
                site,
            });
        }
        let outcome = match prim {
            Prim::Revocable => {
                let [held] = values.as_slice() else {
                    return Err(self.no_rule(Rule::PCap, "revocable without a capability"));
                };
                self.revocable(held)
            }
            Prim::Revoke => {
                let [Value::Datum(revoker)] = values.as_slice() else {
                    return Err(self.no_rule(Rule::PCap, "revoke without a revoker"));
                };
                self.revoke(revoker)?;
                crate::prim::done(Value::unit())
            }
            Prim::Files(op) => self.file_operation(op, &values)?,
            Prim::Component(module, op) => {
                let request = crate::foreign::component(self.program, module, op, &values)
                    .map_err(|what| self.no_rule(Rule::PComponent, what))?;
                return self.component(prim, request, temps, site);
            }
            _ => {
                let mut host = crate::prim::Host::new(
                    self.program,
                    &mut *self.driver,
                    &mut self.stdout,
                    &mut self.stderr,
                    &mut self.remembered,
                );
                let outcome = crate::prim::apply(&mut host, prim, values);
                if host.requested() {
                    self.fire(Rule::PDriver);
                }
                outcome
            }
        };
        self.finish_primitive(prim, writeback, temps, site, outcome)
    }

    fn finish_primitive(
        &mut self,
        prim: Prim,
        writeback: Vec<(Fixed, bool)>,
        mut temps: Vec<Value>,
        site: Site,
        outcome: Outcome,
    ) -> Stepped {
        match outcome {
            Outcome::Done { value, inout, rest } => {
                for ((fixed, _), value) in writeback.into_iter().zip(inout) {
                    if let Err(fault) = self.write(&fixed, value, &mut temps) {
                        return self.fault(fault, Rule::PPure);
                    }
                }
                let held = temps.into_iter().chain(rest).collect();
                self.unwind_values(held, site, Pending::Value(value));
            }
            Outcome::Undefined(what) => return Err(self.no_rule(crate::prim::rule(prim), what)),
            Outcome::Outside(what) => {
                let rule = crate::prim::rule(prim);
                return Err(self.stuck(rule, Monitor::Outside, what.to_string()));
            }
            Outcome::Failed { fail, mut rest } => {
                for (fixed, copy) in writeback {
                    if !copy {
                        continue;
                    }
                    if rest.is_empty() {
                        return Err(self.no_rule(
                            crate::prim::rule(prim),
                            "a failed primitive that keeps its inout argument",
                        ));
                    }
                    let original = rest.remove(0);
                    if let Err(fault) = self.write(&fixed, original, &mut temps) {
                        return self.fault(fault, Rule::PPure);
                    }
                }
                let failure = match fail {
                    Fail::Panic(message) => self.failure(Kind::Panic, message, site),
                    Fail::ComponentTrap(message) => {
                        self.failure(Kind::ComponentTrap, message, site)
                    }
                    Fail::ComponentFuel(limit) => {
                        self.failure(Kind::ComponentFuel(limit), String::new(), site)
                    }
                    Fail::Exit(code) => {
                        self.failure(Kind::Terminate(code), format!("exit({code})"), site)
                    }
                };
                let held = temps.into_iter().chain(rest).collect();
                let failure = Box::new(failure);
                self.raised(&failure);
                self.unwind_values(held, site, Pending::Signal(Signal::Fail(failure)));
            }
        }
        Ok(())
    }

    /// `[R-CLEAN]` and `[R-UNWIND]` at a scope's end: its live owners, newest first. A failing
    /// `Close[d]` whose argument is still whole cleans that argument's fields last, never `Close[d]` of it.
    fn leave_scope(&mut self, scope: &Scope, pending: Pending) -> Stepped {
        let failing = matches!(pending, Pending::Signal(Signal::Fail(_)));
        self.fire(if failing { Rule::RUnwind } else { Rule::RClean });
        let (inout, retiring) = match &scope.kind {
            ScopeKind::Entry { inout, retiring } => (inout.as_slice(), *retiring),
            ScopeKind::Block { .. } | ScopeKind::Body => (&[][..], None),
        };
        let base = self.act().base;
        let mut plan = Vec::new();
        for &slot in scope.declared.iter().rev() {
            if !failing && inout.contains(&slot) {
                continue;
            }
            let value = match std::mem::replace(&mut self.store[base + slot as usize], Slot::Empty)
            {
                Slot::Val(value) => value,
                Slot::Empty | Slot::Loan(_) => continue,
            };
            if retiring == Some(slot)
                && let Value::Datum(datum) = &value
                && let Some(tag) = datum.tag
            {
                if !failing {
                    return Err(
                        self.no_rule(Rule::RClean, "a close that leaves its argument whole")
                    );
                }
                self.retire(tag)?;
                for field in datum.fields.iter().rev() {
                    plan_of(field.clone(), &mut plan);
                }
                continue;
            }
            plan_of(value, &mut plan);
        }
        self.run_plan(plan, scope.site, pending);
        Ok(())
    }

    fn select(&mut self, term: &T, from: usize, scrutinee: Value) -> Stepped {
        let Term::Match(_, arms) = &**term else {
            unreachable!("a match frame holds its match")
        };
        for (index, arm) in arms.iter().enumerate().skip(from) {
            let mut matched = Matched::default();
            if !matches(&arm.pat, &scrutinee, &mut matched) {
                continue;
            }
            self.fire(Rule::GPattern);
            if let Some(guard) = &arm.guard {
                let base = self.act().base;
                for ((_, slot), value) in &matched.binds {
                    self.store[base + *slot as usize] = Slot::Loan(value.clone());
                }
                let guard = Rc::clone(guard);
                self.frames.push(Frame::Guard {
                    term: Rc::clone(term),
                    arm: index,
                    scrutinee,
                    matched,
                });
                self.control = Control::Eval(guard);
                return Ok(());
            }
            return self.commit_arm(term, index, matched);
        }
        Err(self.no_rule(Rule::RControl, "a match no arm takes"))
    }

    /// `[R-CONTROL]`: the arm's bindings, its wildcards' linear parts abandoned in reverse structural order, its body.
    fn commit_arm(&mut self, term: &T, index: usize, matched: Matched) -> Stepped {
        self.fire(Rule::RControl);
        let Term::Match(_, arms) = &**term else {
            unreachable!("a match frame holds its match")
        };
        let arm = &arms[index];
        let base = self.act().base;
        let mut declared = Vec::with_capacity(matched.binds.len());
        for ((_, slot), value) in matched.binds {
            self.store[base + slot as usize] = Slot::Val(value);
            declared.push(slot);
        }
        for tag in matched.retired {
            self.retire(tag)?;
        }
        self.frames.push(Frame::Scope(Scope {
            declared,
            site: arm.end,
            kind: ScopeKind::Body,
        }));
        self.drop_parts(matched.drops, arm.site, Pending::Eval(Rc::clone(&arm.body)));
        Ok(())
    }

    /// A `bind` statement or a loop binder: its bindings join the innermost scope.
    fn bind(&mut self, pat: &Pat, value: &Value, site: Site, pending: Pending) -> Stepped {
        let mut matched = Matched::default();
        if !matches(pat, value, &mut matched) {
            return Err(self.no_rule(Rule::RControl, "a binding its value refutes"));
        }
        self.fire(Rule::GPattern);
        let base = self.acts.last().expect("a running activation").base;
        let Some(Frame::Scope(scope)) = self.frames.last_mut() else {
            return Err(self.no_rule(Rule::RControl, "a binding outside a scope"));
        };
        for ((_, slot), value) in matched.binds {
            self.store[base + slot as usize] = Slot::Val(value);
            scope.declared.push(slot);
        }
        for tag in matched.retired {
            self.retire(tag)?;
        }
        self.drop_parts(matched.drops, site, pending);
        Ok(())
    }

    fn drop_parts(&mut self, drops: Vec<Value>, site: Site, pending: Pending) {
        let mut plan = Vec::new();
        for value in drops.into_iter().rev() {
            plan_of(value, &mut plan);
        }
        if !plan.is_empty() {
            self.fire(Rule::RDrop);
        }
        self.run_plan(plan, site, pending);
    }

    fn pass(&mut self, term: &T, mut iter: Iter) -> Stepped {
        self.fire(Rule::RControl);
        let Term::Loop(Loop::Iterate { pat, linear, .. }, body, _) = &**term else {
            unreachable!("an iteration frame holds its loop")
        };
        let mut last_value = false;
        let item = match &mut iter {
            Iter::List { items, next } if *next < items.len() => {
                let at = *next;
                *next += 1;
                if *linear {
                    items
                        .get_mut(at)
                        .map(|item| std::mem::replace(item, Value::Hole))
                } else {
                    items.get(at).cloned()
                }
            }
            Iter::Range {
                next,
                end,
                inclusive: true,
            } if *next <= *end => {
                let item = *next;
                if item == *end {
                    last_value = true;
                } else {
                    *next += 1;
                }
                Some(Value::Int(item))
            }
            Iter::Range {
                next,
                end,
                inclusive: false,
            } if *next < *end => {
                let item = *next;
                *next += 1;
                Some(Value::Int(item))
            }
            Iter::Down { next, last } => {
                let item = *next;
                if item == *last {
                    last_value = true;
                } else {
                    *next -= 1;
                }
                Some(Value::Int(item))
            }
            Iter::List { .. } | Iter::Range { .. } | Iter::Done => None,
        };
        if last_value {
            iter = Iter::Done;
        }
        let Some(item) = item else {
            self.unwind_values(
                remainder(iter),
                loop_site(term),
                Pending::Value(Value::unit()),
            );
            return Ok(());
        };
        let Term::Block(_, _, site) = **body else {
            unreachable!("a loop's body is a block")
        };
        let body = Rc::clone(body);
        self.frames.push(Frame::Iterate(Rc::clone(term), iter));
        self.frames.push(Frame::Scope(Scope {
            declared: Vec::new(),
            site,
            kind: ScopeKind::Body,
        }));
        self.bind(pat, &item, site, Pending::Eval(body))
    }

    /// `[R-CONST]`: the dependencies in `K` order, then the initializer in a root frame; the first outcome is cached.
    fn force(&mut self, id: u32) -> Stepped {
        match self.consts[id as usize].clone() {
            Forced::Value(value) => {
                self.fire(Rule::RConst);
                self.control = Control::Value(value);
            }
            Forced::Failed(failure) => {
                self.fire(Rule::RConst);
                self.raise(failure);
            }
            Forced::Forcing => return Err(self.no_rule(Rule::RConst, "a constant forcing itself")),
            Forced::Unforced => {
                self.consts[id as usize] = Forced::Forcing;
                self.constant(id, 0)?;
            }
        }
        Ok(())
    }

    fn constant(&mut self, id: u32, from: usize) -> Stepped {
        let constant = &self.program.consts[id as usize];
        for (index, dep) in constant.deps.iter().enumerate().skip(from) {
            if matches!(self.consts[*dep as usize], Forced::Unforced) {
                self.frames.push(Frame::Constant { id, dep: index + 1 });
                return self.force(*dep);
            }
        }
        self.frames.push(Frame::ConstInit(id));
        let base = self.store.len();
        self.acts.push(Act {
            base,
            closure: None,
        });
        self.store
            .resize(base + constant.slots as usize, Slot::Empty);
        self.control = Control::Eval(Rc::clone(&constant.init));
        Ok(())
    }

    fn constant_failed(&mut self, id: u32, signal: Signal) {
        if let Signal::Fail(failure) = &signal {
            self.consts[id as usize] = Forced::Failed(failure.clone());
        }
        self.control = Control::Signal(signal);
    }

    /// `[R-MAIN]` for a root value: `Err(e)` is code 1 with redacted `Show(e)`, anything else code 0.
    fn finish_value(&mut self, value: &Value) {
        self.fire(Rule::RMain);
        let error = match value {
            Value::Datum(datum) if datum.data == self.program.result && datum.ctor == 1 => {
                Some(crate::prim::redacted(
                    self.remembered.as_deref(),
                    crate::value::display(self.program, &datum.fields[0]),
                ))
            }
            _ => None,
        };
        self.finished = Some((u8::from(error.is_some()), error));
    }

    fn finish_failure(&mut self, failure: &Failure) {
        self.fire(Rule::RMain);
        self.finished = Some(match failure.kind {
            Kind::Terminate(code) => {
                let cleanup_failed = render::causes(failure)
                    .any(|cause| !matches!(cause.kind, Kind::Terminate(_) | Kind::Cancel));
                let code = if code == 0 && cleanup_failed { 1 } else { code };
                (code, render::suppressed(self.program, failure))
            }
            Kind::Panic
            | Kind::Limit { .. }
            | Kind::ComponentFuel(_)
            | Kind::ComponentTrap
            | Kind::Cancel
            | Kind::Deadlock => (1, Some(render::failure(self.program, failure))),
        });
    }

    /// T10: every live tag has exactly one owner, and a retired one none.
    fn count_owners(&self) -> Stepped {
        if self.retired.is_empty() {
            return Ok(());
        }
        let mut found = Vec::new();
        registers_tags(&self.control, &self.frames, &self.store, &mut found);
        self.held_tags(&mut found);
        for entry in &self.dirty {
            found.extend_from_slice(&entry.held);
        }
        let mut counts: HashMap<Tag, usize> = HashMap::new();
        for tag in found {
            *counts.entry(tag).or_default() += 1;
        }
        for (index, retired) in self.retired.iter().enumerate() {
            let tag = Tag(index as u64);
            let count = counts.get(&tag).copied().unwrap_or(0);
            if count != usize::from(!retired) {
                let rule = self.trail.back().copied().unwrap_or(Rule::GMachine);
                return Err(self.stuck(
                    rule,
                    Monitor::Owners { tag, count },
                    "an owner count".to_string(),
                ));
            }
        }
        Ok(())
    }
}

/// The owners one task's registers hold.
fn registers_tags(control: &Control, frames: &[Frame], store: &[Slot], found: &mut Vec<Tag>) {
    for slot in store {
        if let Slot::Val(value) = slot {
            tags(value, found);
        }
    }
    if let Control::Value(value) | Control::Signal(Signal::Return(value, _)) = control {
        tags(value, found);
    }
    for frame in frames {
        frame_tags(frame, found);
    }
}

/// `[S-CLEANUP-PLAN]` as entries, in the order `leaves` closes them: each resource leaf's close, and the
/// release of each channel handle outside the leaves at its own position.
fn plan_of(value: Value, plan: &mut Vec<Entry>) {
    if !value.holds() {
        return;
    }
    match value {
        Value::Channel(chan) => plan.push(Entry::Release(vec![chan])),
        Value::Datum(datum) if datum.tag.is_some() => plan.push(Entry::Close(Value::Datum(datum))),
        Value::Datum(datum) => {
            for field in Rc::unwrap_or_clone(datum).fields.into_iter().rev() {
                plan_of(field, plan);
            }
        }
        Value::Tuple(items) => {
            for item in Rc::unwrap_or_clone(items).into_iter().rev() {
                plan_of(item, plan);
            }
        }
        Value::List(items) | Value::Deque(items) => {
            for item in items.held().into_iter().rev() {
                plan_of(item.clone(), plan);
            }
        }
        Value::Map(entries) => {
            for item in entries.held().into_iter().rev() {
                plan_of(item.clone(), plan);
            }
        }
        Value::Closure(closure) => {
            for captured in Rc::unwrap_or_clone(closure).captures.into_iter().rev() {
                if let Captured::Value(value) = captured {
                    plan_of(value, plan);
                }
            }
        }
        _ => {}
    }
}

fn pending_tags(pending: &Pending, found: &mut Vec<Tag>) {
    if let Pending::Value(value) | Pending::Signal(Signal::Return(value, _)) = pending {
        tags(value, found);
    }
}

fn frame_tags(frame: &Frame, found: &mut Vec<Tag>) {
    match frame {
        Frame::Seq { done, .. } => {
            for value in done {
                tags(value, found);
            }
        }
        Frame::BinaryRight(_, value)
        | Frame::RangeEnd(_, value)
        | Frame::Guard {
            scrutinee: value, ..
        } => tags(value, found),
        Frame::Args(args) => {
            for (_, got) in &args.got {
                if let Got::Value(value) | Got::Temp(value) = got {
                    tags(value, found);
                }
            }
        }
        Frame::Return(ret) => {
            for value in &ret.temps {
                tags(value, found);
            }
        }
        Frame::Iterate(_, Iter::List { items, .. }) => {
            for value in items.held() {
                tags(value, found);
            }
        }
        Frame::Clean(clean) => {
            for entry in &clean.plan {
                if let Entry::Close(value) = entry {
                    tags(value, found);
                }
            }
            if let CleanMode::Normal(pending) = &clean.mode {
                pending_tags(pending, found);
            }
        }
        Frame::Op(op) => op.tags(found),
        _ => {}
    }
}

fn index_outside(at: i64, length: usize) -> String {
    format!("index {at} is out of bounds (length {length})")
}

/// The octets or elements a range step selects, or spec/03's slice panic when its bounds do not lie in `0..=len`.
fn selected(step: &Step, len: usize) -> Result<(usize, usize), Fault> {
    let Step::Range {
        start,
        end,
        inclusive,
        site,
    } = step
    else {
        return Err(Fault::NoRule("a range step that is no range"));
    };
    crate::prim::selection(*start, *end, *inclusive, len).ok_or_else(|| {
        Fault::Panic(
            crate::prim::slice_outside(*start, *end, *inclusive, len),
            *site,
        )
    })
}

fn project<'value>(value: &'value Value, step: &Step) -> Result<&'value Value, Fault> {
    match (value, step) {
        (Value::Hole, _) => Err(Fault::Hole),
        (Value::Datum(datum), Step::Field(index)) => datum
            .fields
            .get(*index as usize)
            .ok_or(Fault::NoRule("a field the value lacks")),
        (Value::Tuple(items), Step::Field(index)) => items
            .get(*index as usize)
            .ok_or(Fault::NoRule("a field the value lacks")),
        (Value::List(items), Step::Index(at, site)) => usize::try_from(*at)
            .ok()
            .and_then(|at| items.get(at))
            .ok_or_else(|| Fault::Panic(index_outside(*at, items.len()), *site)),
        (Value::Map(entries), Step::Key(key, site)) => entries
            .get(key)
            .ok_or_else(|| Fault::Panic("no value for this key".to_string(), *site)),
        _ => Err(Fault::NoRule("a path through a value without it")),
    }
}

fn project_mut<'value>(value: &'value mut Value, step: &Step) -> Result<&'value mut Value, Fault> {
    match (value, step) {
        (Value::Hole, _) => Err(Fault::Hole),
        (Value::Datum(datum), Step::Field(index)) => Rc::make_mut(datum)
            .fields
            .get_mut(*index as usize)
            .ok_or(Fault::NoRule("a field the value lacks")),
        (Value::Tuple(items), Step::Field(index)) => Rc::make_mut(items)
            .get_mut(*index as usize)
            .ok_or(Fault::NoRule("a field the value lacks")),
        (Value::List(items), Step::Index(at, site)) => {
            let len = items.len();
            usize::try_from(*at)
                .ok()
                .and_then(|at| items.get_mut(at))
                .ok_or_else(|| Fault::Panic(index_outside(*at, len), *site))
        }
        (Value::Map(entries), Step::Key(key, site)) => entries
            .get_mut(key)
            .ok_or_else(|| Fault::Panic("no value for this key".to_string(), *site)),
        _ => Err(Fault::NoRule("a path through a value without it")),
    }
}

/// `match(q, v)` of `[G-PATTERN]`: bindings, the linear parts wildcards take, and the resources taken apart.
fn matches(pat: &Pat, value: &Value, matched: &mut Matched) -> bool {
    match pat {
        Pat::Wild => {
            if owns_leaf(value) {
                matched.drops.push(value.clone());
            }
            true
        }
        Pat::Bind { slot, position } => {
            matched.binds.insert((*position, *slot), value.clone());
            true
        }
        Pat::Literal(literal) => equal(literal, value),
        Pat::Tuple(items) => match value {
            Value::Tuple(values) if values.len() == items.len() => items
                .iter()
                .zip(values.iter())
                .all(|(item, value)| matches(item, value, matched)),
            _ => false,
        },
        Pat::Ctor(data, ctor, items) => match value {
            Value::Datum(datum) if datum.data == *data && datum.ctor == *ctor => {
                matched.retired.extend(datum.tag);
                items
                    .iter()
                    .zip(&datum.fields)
                    .all(|(item, value)| matches(item, value, matched))
            }
            _ => false,
        },
        Pat::IntRange(low, high, inclusive) => value.integer().is_some_and(|(width, value)| {
            integer_order(width, *low, value).is_le()
                && (integer_order(width, value, *high).is_lt() || (*inclusive && value == *high))
        }),
        Pat::Or(alternatives) => alternatives.iter().any(|alternative| {
            let mut trial = Matched::default();
            let taken = matches(alternative, value, &mut trial);
            if taken {
                matched.binds.extend(trial.binds);
                matched.drops.extend(trial.drops);
                matched.retired.extend(trial.retired);
            }
            taken
        }),
    }
}

fn loop_site(term: &T) -> Site {
    match &**term {
        Term::Loop(_, _, site) => *site,
        _ => unreachable!("a loop frame holds its loop"),
    }
}

/// What the loop still holds: a linear list's unvisited items, or the whole of a non-linear one.
fn remainder(iter: Iter) -> Vec<Value> {
    match iter {
        Iter::List { items, next } if owns_leaf(&Value::List(items.clone())) => {
            items.split_at(next).1.to_vec()
        }
        Iter::List { items, .. } => vec![Value::List(items)],
        Iter::Range { .. } | Iter::Down { .. } | Iter::Done => Vec::new(),
    }
}
