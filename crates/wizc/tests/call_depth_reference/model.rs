use std::collections::BTreeMap;
use std::fmt::Write as _;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Role {
    Root,
    Child,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Origin {
    Host,
    Guest,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) enum Cause {
    Panic,
    Cancellation,
    Termination(u8),
    Depth {
        limit: u32,
        attempted: u64,
        task: Role,
        callee: String,
        origin: Origin,
    },
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) struct Failure {
    pub cause: Cause,
    pub suppressed: Vec<Self>,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) struct Observation {
    pub stdout: String,
    pub code: u8,
    pub failure: Option<Failure>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Kind {
    Guest,
    Cleanup,
    Synthetic,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Phase {
    Body,
    Cleanup,
    Delivery,
}

#[derive(Clone, Debug)]
pub(crate) enum Event {
    Enter {
        task: usize,
        name: &'static str,
        kind: Kind,
        arguments: Vec<&'static str>,
    },
    Own {
        task: usize,
        name: &'static str,
        helper: bool,
    },
    Consume {
        task: usize,
        name: &'static str,
    },
    CleanupOwned {
        task: usize,
        name: &'static str,
    },
    Effect {
        task: usize,
        text: &'static str,
    },
    Signal {
        task: usize,
        cause: Cause,
    },
    End(usize),
    Spawn {
        parent: usize,
        child: usize,
    },
    Join {
        parent: usize,
        child: usize,
    },
    Park(usize),
    Resume(usize),
    Delivery {
        task: usize,
    },
    FailedDelivery {
        task: usize,
        retire_early: bool,
    },
    Finish,
}

#[derive(Clone)]
struct Resource {
    name: &'static str,
    helper: bool,
}

struct Frame {
    kind: Kind,
    phase: Phase,
    entered: bool,
    resources: Vec<Resource>,
    failure: Option<Failure>,
}

#[derive(Default)]
struct Task {
    parent: Option<usize>,
    frames: Vec<Frame>,
    published: bool,
    completed: bool,
    cancelled: bool,
    parked: bool,
    failure: Option<Failure>,
}

struct Model {
    maximum: u32,
    tasks: BTreeMap<usize, Task>,
    stdout: String,
    observations: Vec<Observation>,
}

impl Model {
    fn body_enabled(&self, task: usize) -> bool {
        let state = &self.tasks[&task];
        let shielded = state.frames.iter().any(|frame| frame.kind == Kind::Cleanup);
        (!state.cancelled || shielded)
            && state
                .frames
                .last()
                .is_some_and(|frame| frame.entered && frame.failure.is_none())
    }

    fn enter(&mut self, task: usize, name: &'static str, kind: Kind, arguments: &[&'static str]) {
        self.tasks.entry(task).or_default();
        let state = &self.tasks[&task];
        assert!(!state.completed);
        let root = state.frames.is_empty();
        let enabled = root || kind == Kind::Cleanup || self.body_enabled(task);
        let occupied = state
            .frames
            .iter()
            .filter(|frame| frame.entered && frame.kind == Kind::Guest)
            .count();
        let origin = if root && task == 0 {
            Origin::Host
        } else {
            Origin::Guest
        };
        let mut resources = Vec::new();
        if enabled {
            for name in arguments {
                let owner = self
                    .tasks
                    .get_mut(&task)
                    .unwrap()
                    .frames
                    .last_mut()
                    .expect("argument owner");
                let index = owner
                    .resources
                    .iter()
                    .position(|resource| resource.name == *name)
                    .expect("transferred resource exists");
                resources.push(owner.resources.remove(index));
            }
        }
        let refused = enabled && kind == Kind::Guest && occupied >= self.maximum as usize;
        let failure = refused.then(|| Failure {
            cause: Cause::Depth {
                limit: self.maximum,
                attempted: occupied as u64 + 1,
                task: if task == 0 { Role::Root } else { Role::Child },
                callee: name.to_string(),
                origin,
            },
            suppressed: Vec::new(),
        });
        self.tasks.get_mut(&task).unwrap().frames.push(Frame {
            kind,
            phase: Phase::Body,
            entered: enabled && !refused,
            resources,
            failure,
        });
    }

    fn close(&mut self, task: usize, resource: &Resource) {
        self.enter(task, "close", Kind::Cleanup, &[]);
        writeln!(self.stdout, "closed {}", resource.name).unwrap();
        if resource.helper {
            self.enter(task, "helper", Kind::Guest, &[]);
            if self.body_enabled(task) {
                self.stdout.push_str("helper\n");
            }
            self.end(task);
        }
        self.end(task);
    }

    fn checkpoint(&mut self, task: usize) {
        let state = self.tasks.get_mut(&task).unwrap();
        let shielded = state.frames.iter().any(|frame| frame.kind == Kind::Cleanup);
        let frame = state.frames.last_mut().expect("live frame");
        if state.cancelled && !shielded && frame.phase == Phase::Body && frame.failure.is_none() {
            frame.failure = Some(Failure {
                cause: Cause::Cancellation,
                suppressed: Vec::new(),
            });
        }
    }

    fn end(&mut self, task: usize) {
        self.checkpoint(task);
        self.tasks
            .get_mut(&task)
            .unwrap()
            .frames
            .last_mut()
            .unwrap()
            .phase = Phase::Cleanup;
        loop {
            let resource = self
                .tasks
                .get_mut(&task)
                .unwrap()
                .frames
                .last_mut()
                .unwrap()
                .resources
                .pop();
            let Some(resource) = resource else { break };
            self.close(task, &resource);
        }
        let state = self.tasks.get_mut(&task).unwrap();
        let retired = state.frames.pop().unwrap();
        if let Some(parent) = state.frames.last_mut() {
            if let Some(failure) = retired.failure {
                append(&mut parent.failure, failure);
            }
            return;
        }
        state.completed = true;
        state.failure = retired.failure;
        let parent = state.parent;
        let failure = state.failure.clone();
        if let (Some(parent), Some(failure)) = (parent, failure) {
            let primary = &mut self
                .tasks
                .get_mut(&parent)
                .unwrap()
                .frames
                .last_mut()
                .unwrap()
                .failure;
            if failure.cause == Cause::Cancellation {
                for suppressed in failure.suppressed {
                    append(primary, suppressed);
                }
            } else {
                append(primary, failure);
                for sibling in self.tasks.values_mut().filter(|sibling| {
                    sibling.parent == Some(parent) && sibling.published && !sibling.completed
                }) {
                    sibling.cancelled = true;
                }
            }
        }
    }

    fn event(&mut self, event: &Event) {
        match event {
            Event::Enter {
                task,
                name,
                kind,
                arguments,
            } => self.enter(*task, name, *kind, arguments),
            Event::Own { task, name, helper } if self.body_enabled(*task) => {
                self.tasks
                    .get_mut(task)
                    .unwrap()
                    .frames
                    .last_mut()
                    .unwrap()
                    .resources
                    .push(Resource {
                        name,
                        helper: *helper,
                    });
            }
            Event::Consume { task, name } if self.body_enabled(*task) => {
                let frame = self.tasks.get_mut(task).unwrap().frames.last_mut().unwrap();
                let index = frame
                    .resources
                    .iter()
                    .position(|resource| resource.name == *name)
                    .expect("consumed owner");
                frame.resources.remove(index);
            }
            Event::CleanupOwned { task, name } => {
                let frame = self.tasks.get_mut(task).unwrap().frames.last_mut().unwrap();
                frame.phase = Phase::Cleanup;
                let index = frame
                    .resources
                    .iter()
                    .position(|resource| resource.name == *name)
                    .expect("cleanup owner");
                let resource = frame.resources.remove(index);
                self.enter(*task, "close", Kind::Cleanup, &[]);
                writeln!(self.stdout, "closed {}", resource.name).unwrap();
            }
            Event::Effect { task, text } if self.body_enabled(*task) => self.stdout.push_str(text),
            Event::Signal { task, cause } if self.body_enabled(*task) => {
                append(
                    &mut self
                        .tasks
                        .get_mut(task)
                        .unwrap()
                        .frames
                        .last_mut()
                        .unwrap()
                        .failure,
                    Failure {
                        cause: cause.clone(),
                        suppressed: Vec::new(),
                    },
                );
            }
            Event::End(task) => self.end(*task),
            Event::Spawn { parent, child } => {
                assert!(self.body_enabled(*parent));
                assert!(!self.tasks.contains_key(child));
                self.tasks.insert(
                    *child,
                    Task {
                        parent: Some(*parent),
                        ..Task::default()
                    },
                );
                self.enter(*child, "fn(..)", Kind::Guest, &[]);
                let state = self.tasks.get_mut(child).unwrap();
                state.published = state.frames[0].entered;
            }
            Event::Join { parent, child } => {
                assert_eq!(self.tasks[child].parent, Some(*parent));
                assert!(self.tasks[child].published);
                assert!(self.tasks[child].completed);
            }
            Event::Park(task) => self.tasks.get_mut(task).unwrap().parked = true,
            Event::Resume(task) => {
                assert!(self.tasks[task].parked);
                self.tasks.get_mut(task).unwrap().parked = false;
                self.checkpoint(*task);
            }
            Event::Delivery { task } => {
                self.tasks
                    .get_mut(task)
                    .unwrap()
                    .frames
                    .last_mut()
                    .unwrap()
                    .phase = Phase::Delivery;
            }
            Event::FailedDelivery { task, retire_early } => {
                let frame = self.tasks.get_mut(task).unwrap().frames.last_mut().unwrap();
                frame.phase = Phase::Delivery;
                frame.resources.insert(
                    0,
                    Resource {
                        name: "result",
                        helper: true,
                    },
                );
                frame.failure = Some(Failure {
                    cause: Cause::Panic,
                    suppressed: Vec::new(),
                });
                if *retire_early {
                    let frame = self.tasks.get_mut(task).unwrap().frames.pop().unwrap();
                    append(
                        &mut self
                            .tasks
                            .get_mut(task)
                            .unwrap()
                            .frames
                            .last_mut()
                            .unwrap()
                            .failure,
                        frame.failure.unwrap(),
                    );
                    for resource in frame.resources.into_iter().rev() {
                        self.close(*task, &resource);
                    }
                } else {
                    self.end(*task);
                }
            }
            Event::Finish => {
                assert!(
                    self.tasks
                        .values()
                        .all(|task| task.completed && task.frames.is_empty())
                );
                let failure = self.tasks[&0].failure.clone();
                let code = match &failure {
                    None => 0,
                    Some(Failure {
                        cause: Cause::Termination(0),
                        suppressed,
                    }) => {
                        let mut pending: Vec<_> = suppressed.iter().collect();
                        let mut code = 0;
                        while let Some(failure) = pending.pop() {
                            if matches!(failure.cause, Cause::Panic | Cause::Depth { .. }) {
                                code = 1;
                            }
                            pending.extend(&failure.suppressed);
                        }
                        code
                    }
                    Some(Failure {
                        cause: Cause::Termination(code),
                        ..
                    }) => *code,
                    Some(_) => 1,
                };
                self.observations.push(Observation {
                    stdout: std::mem::take(&mut self.stdout),
                    code,
                    failure,
                });
                self.tasks.clear();
            }
            Event::Own { .. }
            | Event::Consume { .. }
            | Event::Effect { .. }
            | Event::Signal { .. } => {}
        }
    }
}

fn append(primary: &mut Option<Failure>, failure: Failure) {
    if let Some(primary) = primary {
        primary.suppressed.push(failure);
    } else {
        *primary = Some(failure);
    }
}

pub(crate) fn simulate(maximum: u32, events: &[Event]) -> Vec<Observation> {
    let mut model = Model {
        maximum,
        tasks: BTreeMap::new(),
        stdout: String::new(),
        observations: Vec::new(),
    };
    for event in events {
        model.event(event);
    }
    assert!(model.tasks.is_empty(), "every scenario finishes its owners");
    model.observations
}
