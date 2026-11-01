#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub(crate) enum Cause {
    Panic(String),
    Cancellation,
    Termination(u8),
    Depth {
        limit: u32,
        attempted: u64,
        child: bool,
        callee: String,
        host: bool,
    },
}

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub(crate) struct Failure {
    pub primary: Cause,
    pub suppressed: Vec<Cause>,
}

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Default, Debug)]
pub(crate) struct Observation {
    pub stdout: String,
    pub failure: Option<Failure>,
}

#[derive(Clone, Debug)]
pub(crate) enum Case {
    NewestFirst,
    TryPropagation,
    OrdinaryWriteback,
    PanicInout,
    Structural {
        failing: Option<usize>,
        primary: bool,
    },
    FailingInout,
    PendingBuiltin,
    PendingBlock(bool),
}

enum Owned {
    Resource {
        name: String,
        prefix: &'static str,
        failure: Option<String>,
        helper: bool,
    },
    Group(Vec<Self>),
}

impl Owned {
    fn ledger(name: &str) -> Self {
        Self::Resource {
            name: name.into(),
            prefix: "closed",
            failure: None,
            helper: false,
        }
    }

    fn fragile(name: &str, failure: Option<String>) -> Self {
        Self::Resource {
            name: name.into(),
            prefix: "closing",
            failure,
            helper: false,
        }
    }

    fn rename(&mut self, to: &str) {
        let Self::Resource { name, .. } = self else {
            panic!("rename requires a leaf")
        };
        *name = to.into();
    }
}

#[derive(Default)]
struct Frame {
    owners: Vec<Option<Owned>>,
    pending: Option<Owned>,
}

#[derive(Default)]
struct Machine {
    frames: Vec<Frame>,
    observation: Observation,
    depth: u32,
    maximum: u32,
}

impl Machine {
    fn enter(&mut self) {
        self.frames.push(Frame::default());
        self.depth += 1;
    }

    fn admit(&mut self, name: &str) -> bool {
        if self.depth == self.maximum {
            self.signal(Cause::Depth {
                limit: self.maximum,
                attempted: u64::from(self.depth) + 1,
                child: false,
                callee: name.into(),
                host: self.depth == 0,
            });
            false
        } else {
            self.enter();
            true
        }
    }

    fn own(&mut self, value: Owned) -> usize {
        let frame = self.frames.last_mut().expect("an admitted frame");
        let id = frame.owners.len();
        frame.owners.push(Some(value));
        id
    }

    fn take(&mut self, id: usize) -> Owned {
        self.frames.last_mut().unwrap().owners[id]
            .take()
            .expect("a live owner")
    }

    fn restore(&mut self, id: usize, value: Owned) {
        assert!(self.frames.last().unwrap().owners[id].is_none());
        self.frames.last_mut().unwrap().owners[id] = Some(value);
    }

    fn signal(&mut self, cause: Cause) {
        match &mut self.observation.failure {
            Some(failure) => failure.suppressed.push(cause),
            slot @ None => {
                *slot = Some(Failure {
                    primary: cause,
                    suppressed: Vec::new(),
                });
            }
        }
    }

    fn print(&mut self, text: &str) {
        self.observation.stdout.push_str(text);
        self.observation.stdout.push('\n');
    }

    fn close(&mut self, value: Owned) {
        match value {
            Owned::Group(values) => {
                for value in values.into_iter().rev() {
                    self.close(value);
                }
            }
            Owned::Resource {
                name,
                prefix,
                failure,
                helper,
            } => {
                self.print(&format!("{prefix} {name}"));
                if let Some(message) = failure {
                    self.signal(Cause::Panic(message));
                }
                if helper && self.admit("helper") {
                    if self.admit("cleanup_leaf") {
                        self.leave();
                    }
                    self.leave();
                }
            }
        }
    }

    fn leave(&mut self) -> Option<Owned> {
        let frame = self.frames.pop().expect("a frame to retire");
        for value in frame.owners.into_iter().rev().flatten() {
            self.close(value);
        }
        if self.observation.failure.is_some() {
            if let Some(value) = frame.pending {
                self.close(value);
            }
            self.depth -= 1;
            None
        } else {
            self.depth -= 1;
            frame.pending
        }
    }
}

pub(crate) fn cases() -> Vec<Case> {
    let mut cases = vec![
        Case::NewestFirst,
        Case::TryPropagation,
        Case::OrdinaryWriteback,
        Case::PanicInout,
        Case::FailingInout,
        Case::PendingBuiltin,
        Case::PendingBlock(false),
        Case::PendingBlock(true),
    ];
    for failing in [None, Some(0), Some(1)] {
        for primary in [false, true] {
            cases.push(Case::Structural { failing, primary });
        }
    }
    cases
}

pub(crate) fn evaluate(case: &Case) -> Observation {
    let mut machine = Machine {
        maximum: 32,
        ..Machine::default()
    };
    machine.enter();
    match case {
        Case::NewestFirst => {
            machine.enter();
            for name in ["a", "b", "c"] {
                machine.own(Owned::ledger(name));
            }
            assert!(machine.leave().is_none());
            machine.print("0");
        }
        Case::TryPropagation => {
            for second in [Some("b"), None] {
                machine.enter();
                let a = machine.own(Owned::ledger("a"));
                let result = if let Some(name) = second {
                    let b = machine.own(Owned::ledger(name));
                    let owned = machine.take(b);
                    machine.close(owned);
                    let owned = machine.take(a);
                    machine.close(owned);
                    "Ok(\"ab\")"
                } else {
                    "Err(\"empty\")"
                };
                machine.leave();
                machine.print(result);
            }
        }
        Case::OrdinaryWriteback => {
            for (old, new, result) in [
                ("first", "early-return", "7"),
                ("second", "err-return", "Err(\"ordinary\")"),
            ] {
                let caller = machine.own(Owned::ledger(old));
                let mut value = machine.take(caller);
                machine.enter();
                value.rename(new);
                let parameter = machine.own(value);
                let delivered = machine.take(parameter);
                machine.leave();
                machine.restore(caller, delivered);
                machine.print(result);
            }
            let second = machine.take(1);
            machine.close(second);
            let first = machine.take(0);
            machine.close(first);
        }
        Case::PanicInout => {
            let caller = machine.own(Owned::ledger("held"));
            let mut value = machine.take(caller);
            machine.enter();
            value.rename("renamed");
            machine.own(value);
            machine.signal(Cause::Panic("assertion failed: 1 == 2".into()));
            machine.leave();
        }
        Case::Structural { failing, primary } => {
            let values = ["first", "second"]
                .into_iter()
                .enumerate()
                .map(|(index, name)| {
                    Owned::fragile(
                        name,
                        (*failing == Some(index)).then(|| "close failed".into()),
                    )
                })
                .collect();
            machine.own(Owned::Group(values));
            if *primary {
                machine.signal(Cause::Panic("boom".into()));
            }
        }
        Case::FailingInout => {
            machine.own(Owned::fragile("guard", None));
            let caller = machine.own(Owned::fragile(
                "borrowed",
                Some("close failed borrowed".into()),
            ));
            let value = machine.take(caller);
            machine.enter();
            machine.own(value);
            machine.signal(Cause::Panic("primary".into()));
            machine.leave();
        }
        Case::PendingBuiltin => {
            machine.enter();
            machine.frames.last_mut().unwrap().pending =
                Some(Owned::fragile("chosen", Some("close failed chosen".into())));
            machine.own(Owned::fragile(
                "fallback",
                Some("close failed fallback".into()),
            ));
            machine.leave();
        }
        Case::PendingBlock(fails) => {
            machine.own(Owned::Resource {
                name: "3".into(),
                prefix: "closed",
                failure: None,
                helper: false,
            });
            machine.enter();
            machine.own(Owned::Resource {
                name: "1".into(),
                prefix: "closed",
                failure: fails.then(|| "division by zero".into()),
                helper: false,
            });
            machine.frames.last_mut().unwrap().pending = Some(Owned::Resource {
                name: "2".into(),
                prefix: "closed",
                failure: None,
                helper: false,
            });
            if let Some(value) = machine.leave() {
                machine.close(value);
            }
        }
    }
    assert!(machine.leave().is_none());
    assert!(machine.frames.is_empty());
    machine.observation
}

pub(crate) fn mutating_depth(maximum: u32, helper_on_close: bool) -> Observation {
    let mut machine = Machine {
        maximum,
        ..Machine::default()
    };
    if !machine.admit("main") {
        return machine.observation;
    }
    let collection = machine.own(Owned::Group(vec![Owned::ledger("a"), Owned::ledger("b")]));
    let Owned::Group(values) = machine.take(collection) else {
        unreachable!()
    };
    let mut remaining: Vec<Option<Owned>> = values.into_iter().map(Some).collect();
    for element in &mut remaining {
        let mut binder = element.take().unwrap();
        if machine.admit("mutate") {
            let Owned::Resource { name, helper, .. } = &mut binder else {
                unreachable!()
            };
            *name = format!("touched {name}");
            *helper = helper_on_close;
            let parameter = machine.own(binder);
            if machine.admit("leaf") {
                machine.leave();
                let delivered = machine.take(parameter);
                machine.leave();
                *element = Some(delivered);
            } else {
                machine.leave();
            }
        } else {
            machine.close(binder);
        }
        if machine.observation.failure.is_some() {
            break;
        }
    }
    machine.restore(
        collection,
        Owned::Group(remaining.into_iter().flatten().collect()),
    );
    machine.leave();
    assert_eq!(machine.depth, 0);
    assert!(machine.frames.is_empty());
    machine.observation
}

#[test]
fn mutated_binders_stay_owned_at_refusal_and_cleanup_keeps_frame_depth() {
    let refused = mutating_depth(2, true);
    assert_eq!(refused.stdout, "closed touched a\nclosed b\n");
    assert_eq!(
        refused.failure,
        Some(Failure {
            primary: Cause::Depth {
                limit: 2,
                attempted: 3,
                child: false,
                callee: "leaf".into(),
                host: false,
            },
            suppressed: vec![Cause::Depth {
                limit: 2,
                attempted: 3,
                child: false,
                callee: "helper".into(),
                host: false,
            }],
        })
    );
    assert_eq!(
        mutating_depth(3, true),
        Observation {
            stdout: "closed touched b\nclosed touched a\n".into(),
            failure: None,
        }
    );
}

#[test]
fn delivery_holes_pending_results_and_failure_order_have_hand_controls() {
    assert_eq!(cases().len(), 14);
    assert_eq!(
        evaluate(&Case::OrdinaryWriteback),
        Observation {
            stdout: "7\nErr(\"ordinary\")\nclosed err-return\nclosed early-return\n".into(),
            failure: None,
        }
    );
    assert_eq!(
        evaluate(&Case::PendingBuiltin),
        Observation {
            stdout: "closing fallback\nclosing chosen\n".into(),
            failure: Some(Failure {
                primary: Cause::Panic("close failed fallback".into()),
                suppressed: vec![Cause::Panic("close failed chosen".into())],
            }),
        }
    );
    assert_eq!(
        evaluate(&Case::FailingInout).stdout,
        "closing borrowed\nclosing guard\n"
    );
    assert_eq!(
        evaluate(&Case::PendingBlock(true)).stdout,
        "closed 1\nclosed 2\nclosed 3\n"
    );
}
