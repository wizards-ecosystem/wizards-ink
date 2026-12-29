//! Generated programs over nested scopes, supervised bodies, closes that wait, and tasks that fail, are cancelled or
//! never return, run on the VM, native code and the reference oracle, which must print, fail and end alike: random
//! differential testing (`McKeeman`, 1998) of recorded choices shrunk as Hypothesis shrinks them (ECOOP 2020). Every
//! printed line carries the simulated time, so a wait that lasts longer on one engine shows.

use std::cell::Cell;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::Duration;

use crate::generated::{self, Choices, Engine, Launched, Recorded, Replayed, Rng, Seen, per_seed};
use crate::shrink;

const HEADER: &str = include_str!("../fixtures/embedded/templates/differential/scopes-01.wzi");

/// Programs of one seed, compiled as one module: the prelude costs more to check than they do.
const BATCH: usize = 25;
const DEPTH: usize = 4;
const STATEMENTS: usize = 5;
const NODES: usize = 26;
const DELAYS: [usize; 8] = [0, 1, 2, 3, 5, 8, 13, 21];
const HANG: Duration = Duration::from_secs(20);
/// A program known to disagree is run many times while it shrinks.
const SHRINKING_HANG: Duration = Duration::from_secs(1);
const SHRUNK: usize = 6;
/// Each run that never ends keeps its thread, so shrinking stops after this many.
const HANGS: usize = 8;
const NO_END: &str = "no end within";

const VM: usize = 0;

struct Writer<'rng, C> {
    rng: &'rng mut C,
    index: usize,
    nodes: usize,
    items: String,
    /// The listeners used so far, each made by the program's first lines and moved to its one use.
    listeners: Vec<usize>,
}

impl<C: Choices> Writer<'_, C> {
    fn delay(&mut self) -> usize {
        DELAYS[self.rng.below(DELAYS.len())]
    }

    fn block(&mut self, depth: usize, tasks: Option<&mut Vec<usize>>) -> String {
        self.statements(depth, tasks) + "()\n"
    }

    /// `tasks` holds the handles these may join or cancel, and `None` where no scope encloses them lexically.
    fn statements(&mut self, depth: usize, mut tasks: Option<&mut Vec<usize>>) -> String {
        let mut text = String::new();
        for _ in 0..STATEMENTS {
            if self.nodes >= NODES {
                break;
            }
            let nested = if depth < DEPTH { 12 } else { 0 };
            let kind = self.rng.below(17 + nested);
            if kind < 2 {
                break;
            }
            self.nodes += 1;
            let at = self.nodes;
            let statement = match kind {
                2 => match self.rng.below(3) {
                    0 => format!("print(\"line {at} at {{time.monotonic_ms()}}\")"),
                    1 => {
                        let name = format!("k{}_n{at}", self.index);
                        let item = format!("let {name}: Int = 40 + {at}\n\n");
                        self.items.push_str(&item);
                        format!("print(\"constant {{{name}}}\")")
                    }
                    _ => format!("print(\"default {{raised({at})}}\")"),
                },
                3 => format!("note(\"note {at}\")"),
                4 | 5 => format!("time.sleep_ms({})", self.delay()),
                6 => format!(
                    "tick({}, {})",
                    1 + self.rng.below(12),
                    1 + self.rng.below(3)
                ),
                7 | 8 if tasks.is_none() => format!("boom(\"boom {at}\")"),
                7 | 8 | 17..=19 => self.resource(at, depth),
                9 => format!("let _: Int? = g{}.receive()", self.rng.below(2)),
                10 => format!("g{}.send({at})", self.rng.below(2)),
                11 => format!("g{}.close()", self.rng.below(2)),
                12 => {
                    self.listeners.push(at);
                    format!("await_nobody(idle{at})")
                }
                13 => match self.rng.below(3) {
                    0 => "let _ = spin()".to_string(),
                    1 => format!("for _ in 0..5000 {{\nlet turn{at} = {at}\n}}"),
                    _ => format!("var turn{at} = 0\nwhile turn{at} < 5000 {{\nturn{at} += 1\n}}"),
                },
                14 | 15 => match tasks.as_deref_mut().and_then(Vec::pop) {
                    Some(task) if kind == 14 => format!("t{task}.join()"),
                    Some(task) => format!("t{task}.cancel()"),
                    None => format!("time.sleep_ms({})", self.delay()),
                },
                16 => {
                    let ms = self.delay();
                    format!("time.sleep_ms({ms})\nboom(\"boom {at}\")")
                }
                20 => {
                    let body = match tasks.as_deref_mut() {
                        Some(tasks) => {
                            let body = self.block(depth + 1, Some(tasks));
                            tasks.retain(|task| *task < at);
                            body
                        }
                        None => self.block(depth + 1, Some(&mut Vec::new())),
                    };
                    format!("scope {{\n{body}}}")
                }
                22 | 23 if tasks.is_some() => {
                    let kept = self.rng.below(2) == 1;
                    let taken = if self.rng.below(3) == 1 {
                        format!("let taken{at} = {}\n", self.made(at, depth, true))
                    } else {
                        String::new()
                    };
                    let mut body = self.block(depth + 1, None);
                    if !taken.is_empty() {
                        body = format!("let held{at} = taken{at}\n{body}");
                    }
                    if kept && let Some(tasks) = tasks.as_deref_mut() {
                        tasks.push(at);
                        format!("{taken}let t{at} = spawn {{\n{body}}}")
                    } else {
                        format!("{taken}let _ = spawn {{\n{body}}}")
                    }
                }
                21..=23 => self.scope_of_tasks(depth),
                25 => format!("loop {{\n{}break\n}}", self.statements(depth + 1, None)),
                26 => self.taking(at, depth),
                27 if tasks.is_some() => {
                    let body = self.statements(depth + 1, None);
                    let made = self.made(at, depth, true);
                    format!("let _ = spawn {{\n{body}{made}\n}}")
                }
                27 | 28 => {
                    let made = self.made(at, depth, false);
                    format!(
                        "match Some({made}) {{\nSome(held{at}) => print(\"arm {at}\")\nNone => ()\n}}"
                    )
                }
                _ => {
                    let body = self.block(depth + 1, None);
                    format!(
                        "match supervise {{\n{body}}} {{\n\
                         Ok(_) => print(\"ok {at} at {{time.monotonic_ms()}}\")\n\
                         Err(fault) => print(\"fault {at} at {{time.monotonic_ms()}}: {{fault.report()}}\")\n}}"
                    )
                }
            };
            text.push_str(&statement);
            text.push('\n');
        }
        text
    }

    /// A call of a function that takes a resource and leaves at its end, by a `return`, or by one out of a scope.
    fn taking(&mut self, at: usize, depth: usize) -> String {
        let before = self.listeners.len();
        let made = self.made(at, depth, false);
        let inside = self.listeners.len();
        let exit = self.rng.below(3);
        let mut scoped = Vec::new();
        let mut body = self.statements(depth + 1, (exit == 2).then_some(&mut scoped));
        if exit > 0 {
            body.push_str("if early {\nreturn\n}\n");
        }
        if exit == 2 {
            body = format!("scope {{\n{body}}}\n");
        }
        let name = format!("{}x{at}", self.index);
        let held = &self.listeners[inside..];
        let fields = each(held, |listener| format!(", idle{listener}: net.Listener"));
        let given = each(held, |listener| format!(", idle{listener}"));
        let effects = effects(self.listeners.len() > before);
        let item = format!(
            "fn f{name}(g0: Channel<Int>, g1: Channel<Int>, early: Bool, taken: R{name}{fields}) uses {effects} {{\n\
             {body}print(\"left {at} at {{time.monotonic_ms()}}\")\n}}\n\n"
        );
        self.items.push_str(&item);
        format!("f{name}(g0, g1, true, {made}{given})")
    }

    fn scope_of_tasks(&mut self, depth: usize) -> String {
        let mut text = "scope {\n".to_string();
        for _ in 0..=self.rng.below(2) {
            let body = self.task(depth + 1);
            let task = format!("let _ = spawn {{\n{body}}}\n");
            text.push_str(&task);
        }
        text.push_str(&self.block(depth + 1, Some(&mut Vec::new())));
        text.push('}');
        text
    }

    /// The body of a task: a block, a failure after a delay, or a resource held for a short or a very long time.
    fn task(&mut self, depth: usize) -> String {
        let kind = self.rng.below(4);
        if kind < 2 {
            return self.block(depth, None);
        }
        self.nodes += 1;
        let at = self.nodes;
        if kind == 2 {
            let ms = self.delay();
            return format!("time.sleep_ms({ms})\nboom(\"boom {at}\")\n()\n");
        }
        let held = self.resource(at, depth);
        let times = [1, 1000][self.rng.below(2)];
        format!("{held}\ntick({times}, 3)\n()\n")
    }

    /// A resource whose `close` runs a block, bound until the block it is in ends, abandoned at once, or queued in a
    /// channel that is kept until then or replaced.
    fn resource(&mut self, at: usize, depth: usize) -> String {
        let form = self.rng.below(5);
        let made = self.made(at, depth, matches!(form, 3 | 4));
        let queue = format!(
            "c{at}: Channel<R{}x{at}> = channel(1)\nc{at}.send({made})",
            self.index
        );
        match form {
            2 => format!("let _ = {made}"),
            3 => format!("let {queue}"),
            4 => format!("var {queue}\nc{at} = channel(1)"),
            _ => format!("let r{at} = {made}"),
        }
    }

    /// The construction of a new resource whose `close` runs a block.
    fn made(&mut self, at: usize, depth: usize, transfer: bool) -> String {
        let before = self.listeners.len();
        let mut body = if transfer {
            match self.rng.below(4) {
                0 => format!("time.sleep_ms({})\n", self.delay()),
                1 => format!(
                    "tick({}, {})\n",
                    1 + self.rng.below(12),
                    1 + self.rng.below(3)
                ),
                2 => format!("scope {{\ntime.sleep_ms({})\n}}\n", self.delay()),
                _ => format!("time.sleep_ms({})\nboom(\"close {at}\")\n", self.delay()),
            }
        } else {
            self.block(depth + 1, None)
        };
        if self.rng.below(2) == 1 {
            body = format!("time.sleep_ms({})\n{body}", self.delay());
        }
        let name = format!("R{}x{at}", self.index);
        let held = if transfer {
            &[][..]
        } else {
            &self.listeners[before..]
        };
        let fields = each(held, |listener| format!("idle{listener}: net.Listener\n"));
        let parts = each(held, |listener| format!(", idle{listener}: idle{listener}"));
        let effects = effects(!held.is_empty());
        let channels = if transfer {
            ""
        } else {
            "g0: Channel<Int>\ng1: Channel<Int>\n"
        };
        let bindings = if transfer {
            String::new()
        } else {
            format!("g0: g0, g1: g1{parts}")
        };
        let item = format!(
            "resource {name} {{\n{channels}{fields}}}\n\n\
             fn close(closing: {name}) uses {effects} {{\n\
             match closing {{\n{name}({bindings}) => {{\n{body}\
             print(\"closed {at} at {{time.monotonic_ms()}}\")\n}}\n}}\n}}\n\n"
        );
        self.items.push_str(&item);
        format!("{name}({bindings})")
    }
}

fn each(numbers: &[usize], text: impl Fn(&usize) -> String) -> String {
    numbers.iter().map(text).collect::<Vec<_>>().concat()
}

fn effects(listens: bool) -> &'static str {
    if listens {
        "io, net.listen, time"
    } else {
        "io, time"
    }
}

/// The items of program `index`, whose entry is `p<index>`.
fn program(rng: &mut impl Choices, index: usize) -> String {
    let mut writer = Writer {
        rng,
        index,
        nodes: 0,
        items: String::new(),
        listeners: Vec::new(),
    };
    let owned = writer.rng.below(3) == 1;
    let owned = if owned {
        writer.nodes += 1;
        let at = writer.nodes;
        writer.resource(at, 1)
    } else {
        String::new()
    };
    let body = writer.scope_of_tasks(0);
    let listeners = each(&writer.listeners, |at| {
        format!("let idle{at} = net.listen(host, 0).unwrap()\n")
    });
    format!(
        "{}fn p{index}(host: net.Host) uses {} {{\n\
         let g0: Channel<Int> = channel(0)\nlet g1: Channel<Int> = channel(1)\n{listeners}\
         {owned}\n{body}\nprint(\"end at {{time.monotonic_ms()}}\")\n}}\n\n",
        writer.items,
        effects(!writer.listeners.is_empty())
    )
}

fn module(programs: &[String]) -> String {
    let indices: Vec<usize> = (0..programs.len()).collect();
    let arms = each(&indices, |index| format!("\"{index}\" => p{index}(host)\n"));
    let programs = programs.concat();
    let effects = effects(programs.contains("net.listen"));
    let source = format!(
        "{HEADER}\n{programs}fn main(caps: Caps) uses env, {effects} {{\n\
         let host = net.host(caps, \"127.0.0.1\").unwrap()\n\
         match env.args().get(1) ?? \"\" {{\n{arms}_ => ()\n}}\n}}\n"
    );
    wizc::fmt::format(&source).unwrap_or(source)
}

/// What each engine made of each of the first `count` programs of `source`, or why the module never ran; a run that
/// does not end within `limit` is the last answer.
fn outcomes(source: &str, count: usize, limit: Duration) -> Result<Vec<Vec<Option<Seen>>>, String> {
    let (send, answers) = mpsc::channel();
    let source = source.to_string();
    std::thread::Builder::new()
        .stack_size(64 << 20)
        .spawn(move || {
            let refused = send.clone();
            let ran = generated::launched(source, &mut |launched: &mut Launched<'_>| {
                let _ = send.send(Ok(None));
                for index in 0..count {
                    let arguments = vec!["main.wzi".to_string(), index.to_string()];
                    for engine in [Engine::Vm, Engine::Native, Engine::Oracle] {
                        let _ = send.send(Ok(Some(launched.seen(engine, &arguments))));
                    }
                }
            });
            if let Err(why) = ran {
                let _ = refused.send(Err(why));
            }
        })
        .expect("the engines' thread starts");
    match answers.recv() {
        Ok(Ok(_)) => {}
        Ok(Err(why)) => return Err(why),
        Err(_) => return Err("the compiler panicked".to_string()),
    }
    let mut seen = Vec::new();
    for _ in 0..count {
        let mut answered = Vec::new();
        for _ in 0..3 {
            match answers.recv_timeout(limit) {
                Ok(Ok(outcome)) => answered.push(outcome.flatten()),
                Ok(Err(why)) => return Err(why),
                Err(end) => {
                    let why = match end {
                        RecvTimeoutError::Timeout => {
                            format!("{NO_END} {} seconds", limit.as_secs())
                        }
                        RecvTimeoutError::Disconnected => "the engine panicked".to_string(),
                    };
                    answered.push(Some((Vec::new(), why, u8::MAX)));
                    seen.push(answered);
                    return Ok(seen);
                }
            }
        }
        seen.push(answered);
    }
    Ok(seen)
}

fn told(outcome: Option<&Seen>) -> String {
    match outcome {
        None => "outside its fragment".to_string(),
        Some((stdout, stderr, exit)) => {
            format!("{}{stderr}exit {exit}", String::from_utf8_lossy(stdout))
        }
    }
}

/// How the engines differ on one program; every generated form lies inside the oracle's fragment.
fn disagreement(answered: &[Option<Seen>]) -> Option<String> {
    let vm = &answered[VM];
    if vm.is_some() && answered.iter().all(|seen| seen == vm) {
        return None;
    }
    let reports: Vec<String> = ["VM", "native code", "oracle"]
        .iter()
        .zip(answered)
        .map(|(name, seen)| format!("--- {name}\n{}\n", told(seen.as_ref())))
        .collect();
    Some(reports.concat())
}

fn replayed(choices: &[usize]) -> String {
    module(&[program(&mut Replayed { choices, at: 0 }, 0)])
}

fn alone(choices: &[usize]) -> Option<String> {
    disagreement(
        outcomes(&replayed(choices), 1, SHRINKING_HANG)
            .ok()?
            .first()?,
    )
}

/// The programs of `seeds` on every engine: how many ran, and a report of each on which they differ, the first few
/// shrunk.
pub(super) fn disagreements(seeds: &[u64]) -> (usize, Vec<String>) {
    let shrinking = AtomicUsize::new(0);
    let answers = per_seed(seeds, |seed| {
        let mut rng = Recorded {
            inner: Rng(seed ^ 0x5343_4f50),
            choices: Vec::new(),
        };
        let mut recorded = Vec::new();
        let mut programs = Vec::new();
        for index in 0..BATCH {
            rng.choices.clear();
            programs.push(program(&mut rng, index));
            recorded.push(rng.choices.clone());
        }
        let source = module(&programs);
        let seen = outcomes(&source, BATCH, HANG).unwrap_or_else(|why| {
            panic!("seed {seed}: the generator wrote a module that {why}\n{source}")
        });
        let ran = seen.len();
        let reports: Vec<String> = seen
            .iter()
            .zip(&recorded)
            .enumerate()
            .filter_map(|(index, (answered, choices))| {
                let why = disagreement(answered)?;
                if shrinking.fetch_add(1, Ordering::Relaxed) >= SHRUNK {
                    return Some(format!("seed {seed}, program {index}"));
                }
                let hangs = Cell::new(0);
                if why.contains(NO_END) {
                    eprintln!("seed {seed}, program {index}: {why}{}", programs[index]);
                }
                let smallest = shrink::smallest_choices(choices, |choices| {
                    if hangs.get() == HANGS {
                        return false;
                    }
                    let why = alone(choices);
                    let hung = why.as_ref().is_some_and(|why| why.contains(NO_END));
                    hangs.set(hangs.get() + usize::from(hung));
                    why.is_some()
                });
                let (source, why) = match alone(&smallest) {
                    Some(why) => (replayed(&smallest), why),
                    None => (programs[index].clone(), why),
                };
                Some(format!("seed {seed}, program {index}:\n{source}{why}"))
            })
            .collect();
        (ran, reports)
    });
    let ran = answers.iter().map(|(ran, _)| ran).sum();
    (
        ran,
        answers
            .into_iter()
            .flat_map(|(_, reports)| reports)
            .collect(),
    )
}
