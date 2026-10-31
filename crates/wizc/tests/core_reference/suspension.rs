use std::collections::{BTreeSet, HashSet};

use super::cleanup::{Cause, Failure, Observation};

#[derive(Clone, Copy, Debug)]
pub(crate) enum Scenario {
    Depth { maximum: u32, helper: bool },
    Shield { panic: bool, close_fails: bool },
}

#[derive(Clone, Copy, Debug)]
enum Step {
    Print(&'static str),
    Own(&'static str),
    Spawn(usize),
    Send(usize),
    Receive(usize),
    Join,
    JoinSender,
    Chain,
    Panic,
    Shield,
    Close,
    Unshield,
    Finish,
}

#[derive(Clone, Debug)]
struct Task {
    pc: usize,
    cleanup: usize,
    started: bool,
    done: bool,
    cancelled: bool,
    shielded: bool,
    owner: Option<&'static str>,
    failures: Vec<Cause>,
}

#[derive(Clone, Debug)]
struct Machine {
    tasks: Vec<Task>,
    scripts: Vec<Vec<Step>>,
    blocked: Vec<Option<(usize, bool)>>,
    observation: Observation,
    scenario: Scenario,
    cleanup_parked: bool,
    steps: usize,
}

impl Machine {
    fn new(scenario: Scenario) -> Self {
        let (root, waiting, failing) = match scenario {
            Scenario::Depth { .. } => (
                vec![
                    Step::Own("root"),
                    Step::Spawn(1),
                    Step::Receive(0),
                    Step::Spawn(2),
                    Step::Receive(2),
                    Step::Send(1),
                    Step::Join,
                    Step::Close,
                    Step::Finish,
                ],
                vec![
                    Step::Own("waiting"),
                    Step::Send(0),
                    Step::Receive(1),
                    Step::Shield,
                    Step::Close,
                    Step::Unshield,
                    Step::Finish,
                ],
                vec![
                    Step::Own("failing"),
                    Step::Chain,
                    Step::Send(2),
                    Step::Shield,
                    Step::Close,
                    Step::Unshield,
                    Step::Finish,
                ],
            ),
            Scenario::Shield { panic, .. } => (
                vec![
                    Step::Spawn(1),
                    Step::Receive(0),
                    Step::Spawn(2),
                    Step::Join,
                    Step::Finish,
                ],
                vec![
                    Step::Own("sibling"),
                    Step::Send(0),
                    Step::Receive(1),
                    Step::Shield,
                    Step::Spawn(3),
                    Step::Print("cleanup receive"),
                    Step::Receive(3),
                    Step::Print("cleanup received"),
                    Step::JoinSender,
                    Step::Close,
                    Step::Unshield,
                    Step::Finish,
                ],
                vec![
                    if panic { Step::Panic } else { Step::Send(1) },
                    Step::Finish,
                ],
            ),
        };
        let cleanup = match scenario {
            Scenario::Depth { .. } => 6,
            Scenario::Shield { .. } => 3,
        };
        Self {
            tasks: (0..4)
                .map(|task| Task {
                    pc: 0,
                    cleanup: match task {
                        0 => cleanup,
                        1 => 3,
                        2 => match scenario {
                            Scenario::Depth { .. } => 3,
                            Scenario::Shield { .. } => 1,
                        },
                        _ => 1,
                    },
                    started: task == 0,
                    done: false,
                    cancelled: false,
                    shielded: false,
                    owner: None,
                    failures: Vec::new(),
                })
                .collect(),
            scripts: vec![
                root,
                waiting,
                failing,
                vec![
                    Step::Print("cleanup helper sending"),
                    Step::Send(3),
                    Step::Print("cleanup helper done"),
                    Step::Finish,
                ],
            ],
            blocked: vec![None; 4],
            observation: Observation::default(),
            scenario,
            cleanup_parked: false,
            steps: 0,
        }
    }

    fn ready(&self, task: usize) -> bool {
        let state = &self.tasks[task];
        if !state.started || state.done || self.blocked[task].is_some() {
            return false;
        }
        match self.scripts[task][state.pc] {
            Step::Join => self.tasks[1..=2].iter().all(|task| task.done),
            Step::JoinSender => self.tasks[3].done,
            _ => true,
        }
    }

    fn append(&mut self, cause: Cause) {
        match &mut self.observation.failure {
            Some(failure) => failure.suppressed.push(cause),
            slot @ None => {
                *slot = Some(Failure {
                    primary: cause,
                    suppressed: Vec::new(),
                })
            }
        }
    }

    fn cancel(&mut self, task: usize) {
        if self.tasks[task].done || !self.tasks[task].started {
            return;
        }
        self.tasks[task].cancelled = true;
        if !self.tasks[task].shielded {
            self.blocked[task] = None;
            self.tasks[task].pc = self.tasks[task].cleanup;
        }
    }

    fn chain(&self, first: &'static str, second: &'static str) -> Option<Cause> {
        let Scenario::Depth { maximum, .. } = self.scenario else {
            return None;
        };
        for (depth, name) in [(2, first), (3, second)] {
            if depth > maximum {
                return Some(Cause::Depth {
                    limit: maximum,
                    attempted: u64::from(depth),
                    child: true,
                    callee: name.into(),
                    host: false,
                });
            }
        }
        None
    }

    fn step(&mut self, task: usize) {
        assert!(self.ready(task));
        self.steps += 1;
        assert!(
            self.steps <= 40,
            "the admitted scripts have finitely many forward steps"
        );
        let action = self.scripts[task][self.tasks[task].pc];
        self.tasks[task].pc += 1;
        match action {
            Step::Print(text) => {
                self.observation.stdout.push_str(text);
                self.observation.stdout.push('\n');
            }
            Step::Own(name) => {
                assert!(self.tasks[task].owner.is_none());
                self.tasks[task].owner = Some(name);
            }
            Step::Spawn(child) => {
                assert!(!self.tasks[child].started);
                assert!(!self.tasks[task].cancelled || self.tasks[task].shielded);
                self.tasks[child].started = true;
            }
            Step::Send(channel) | Step::Receive(channel) => {
                let sending = matches!(action, Step::Send(_));
                let partner = self
                    .blocked
                    .iter()
                    .enumerate()
                    .find_map(|(other, blocked)| {
                        (other != task && *blocked == Some((channel, !sending))).then_some(other)
                    });
                if let Some(other) = partner {
                    self.blocked[other] = None;
                } else {
                    self.blocked[task] = Some((channel, sending));
                    self.cleanup_parked |= self.tasks[task].shielded;
                }
            }
            Step::Join | Step::JoinSender => {}
            Step::Chain => {
                if let Some(cause) = self.chain("trigger", "leaf") {
                    self.tasks[task].failures.push(cause);
                    self.tasks[task].pc = self.tasks[task].cleanup;
                }
            }
            Step::Panic => {
                self.tasks[task].failures.push(Cause::Panic("boom".into()));
                self.tasks[task].pc = self.scripts[task].len() - 1;
            }
            Step::Shield => self.tasks[task].shielded = true,
            Step::Close => {
                let name = self.tasks[task]
                    .owner
                    .take()
                    .expect("an exactly-once close");
                self.observation
                    .stdout
                    .push_str(&format!("closed {name}\n"));
                match self.scenario {
                    Scenario::Depth { helper: true, .. } if name == "waiting" => {
                        if let Some(cause) = self.chain("helper", "cleanup_leaf") {
                            self.tasks[task].failures.push(cause);
                        }
                    }
                    Scenario::Shield {
                        close_fails: true, ..
                    } => {
                        self.tasks[task]
                            .failures
                            .push(Cause::Panic("close failed".into()));
                    }
                    _ => {}
                }
            }
            Step::Unshield => self.tasks[task].shielded = false,
            Step::Finish => {
                assert!(self.tasks[task].owner.is_none());
                self.tasks[task].done = true;
                let failures = std::mem::take(&mut self.tasks[task].failures);
                let failed = !failures.is_empty();
                for failure in failures {
                    self.append(failure);
                }
                if failed && task != 0 && task != 3 {
                    for sibling in [0, 1, 2] {
                        if sibling != task {
                            self.cancel(sibling);
                        }
                    }
                }
            }
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Outcome {
    pub observation: Observation,
    pub cleanup_parked: bool,
    pub quiescent: bool,
}

pub(crate) fn outcomes(scenario: Scenario) -> Vec<Outcome> {
    let mut work = vec![Machine::new(scenario)];
    let mut seen = HashSet::new();
    let mut outcomes = Vec::new();
    while let Some(machine) = work.pop() {
        if !seen.insert(format!("{machine:?}")) {
            continue;
        }
        if machine.tasks[0].done {
            assert!(machine.tasks.iter().all(|task| !task.started || task.done));
            assert!(machine.tasks.iter().all(|task| task.owner.is_none()));
            assert!(machine.blocked.iter().all(Option::is_none));
            outcomes.push(Outcome {
                observation: machine.observation,
                cleanup_parked: machine.cleanup_parked,
                quiescent: true,
            });
            continue;
        }
        let ready: Vec<_> = (0..machine.tasks.len())
            .filter(|&task| machine.ready(task))
            .collect();
        assert!(
            !ready.is_empty(),
            "the admitted rendezvous protocol cannot deadlock: {machine:?}"
        );
        for task in ready {
            let mut next = machine.clone();
            next.step(task);
            work.push(next);
        }
    }
    assert!(!outcomes.is_empty());
    outcomes
}

#[test]
fn shields_suspend_wake_and_join_before_the_scope_retires() {
    for panic in [false, true] {
        for close_fails in [false, true] {
            let outcomes = outcomes(Scenario::Shield { panic, close_fails });
            assert!(outcomes.iter().all(|outcome| outcome.quiescent));
            assert!(outcomes.iter().any(|outcome| outcome.cleanup_parked));
            assert!(outcomes.iter().all(|outcome| {
                let trace = &outcome.observation.stdout;
                trace.lines().count() == 5
                    && trace.find("cleanup receive\n").unwrap()
                        < trace.find("cleanup received\n").unwrap()
                    && trace.find("cleanup received\n").unwrap()
                        < trace.find("closed sibling\n").unwrap()
                    && trace.find("cleanup helper sending\n").unwrap()
                        < trace.find("cleanup helper done\n").unwrap()
                    && trace.find("cleanup helper done\n").unwrap()
                        < trace.find("closed sibling\n").unwrap()
            }));
            let expected = match (panic, close_fails) {
                (false, false) => None,
                (false, true) => Some(Failure {
                    primary: Cause::Panic("close failed".into()),
                    suppressed: Vec::new(),
                }),
                (true, false) => Some(Failure {
                    primary: Cause::Panic("boom".into()),
                    suppressed: Vec::new(),
                }),
                (true, true) => Some(Failure {
                    primary: Cause::Panic("boom".into()),
                    suppressed: vec![Cause::Panic("close failed".into())],
                }),
            };
            assert!(
                outcomes
                    .iter()
                    .all(|outcome| outcome.observation.failure == expected)
            );
        }
    }
}

#[test]
fn all_legal_schedules_keep_typed_child_depth_and_cleanup_failure_order() {
    let refused = outcomes(Scenario::Depth {
        maximum: 2,
        helper: true,
    });
    assert!(refused.iter().all(|outcome| outcome.quiescent));
    assert!(refused.iter().all(|outcome| outcome.observation
        == Observation {
            stdout: "closed failing\nclosed waiting\nclosed root\n".into(),
            failure: Some(Failure {
                primary: Cause::Depth {
                    limit: 2,
                    attempted: 3,
                    child: true,
                    callee: "leaf".into(),
                    host: false
                },
                suppressed: vec![Cause::Depth {
                    limit: 2,
                    attempted: 3,
                    child: true,
                    callee: "cleanup_leaf".into(),
                    host: false
                }],
            }),
        }));
    let success = outcomes(Scenario::Depth {
        maximum: 3,
        helper: true,
    });
    let orderings: BTreeSet<_> = success
        .iter()
        .map(|outcome| outcome.observation.stdout.as_str())
        .collect();
    assert_eq!(
        orderings,
        BTreeSet::from([
            "closed failing\nclosed waiting\nclosed root\n",
            "closed waiting\nclosed failing\nclosed root\n",
        ])
    );
    assert!(
        success
            .iter()
            .all(|outcome| outcome.observation.failure.is_none())
    );
}
