use std::collections::BTreeMap;
use std::io;
use std::rc::Rc;

use super::{HostAction, Machine, Stepped, Stuck};
use crate::host::{
    ExitStatus, HostOp, Identity, Liveness, ProcReply, ProcRequest, Reply, SpawnSpec, Stdio,
};
use crate::prim::{Fail, Outcome};
use crate::rule::Rule;
use crate::term::Program;
use crate::value::{Capability as ValueCapability, Datum, Value};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Op {
    Runner,
    Spawn,
    TakeStdin,
    TakeStdout,
    TakeStderr,
    Read,
    Write,
    Wait,
    Identity,
    Liveness,
    Terminate,
    PipeRelease,
    ChildRelease,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Capability {
    Runner {
        bound: Rc<[String]>,
        restricted: bool,
        id: u64,
        chain: Rc<[usize]>,
    },
}

impl Capability {
    pub(super) fn chain_mut(&mut self) -> Option<&mut Rc<[usize]>> {
        match self {
            Self::Runner { chain, .. } => Some(chain),
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Types {
    pub child: u32,
    pub pipe: u32,
    pub identity: u32,
    pub status: u32,
    pub liveness: u32,
    pub error: u32,
}

#[derive(Default)]
pub(super) struct State {
    next_runner: u64,
    children: BTreeMap<u64, Child>,
}

struct Child {
    runner: u64,
    identity: Option<Identity>,
}

fn done(value: Value) -> Outcome {
    Outcome::Done {
        value,
        inout: vec![],
        rest: vec![],
    }
}

fn ok(program: &Program, value: Value) -> Outcome {
    done(Value::datum(program.result, 0, vec![value]))
}

fn error(program: &Program, name: &str, detail: Value) -> Outcome {
    let Some(variant) = program.data[program.process.error as usize]
        .ctors
        .iter()
        .position(|ctor| &*ctor.name == name)
    else {
        return Outcome::Undefined("missing member of process.Error");
    };
    done(Value::datum(
        program.result,
        1,
        vec![Value::datum(
            program.process.error,
            variant as u32,
            vec![detail],
        )],
    ))
}

fn host_error(program: &Program, error_value: &io::Error, what: &str) -> Outcome {
    let (name, detail) = match error_value.kind() {
        io::ErrorKind::NotFound => ("NotFound", what.to_owned()),
        io::ErrorKind::PermissionDenied => ("PermissionDenied", what.to_owned()),
        io::ErrorKind::Unsupported => ("Unsupported", what.to_owned()),
        _ => ("Other", format!("{what}: {error_value}")),
    };
    error(program, name, Value::str(&detail))
}

fn denied(program: &Program, operation: &str, required: &str, granted: &str) -> Outcome {
    error(
        program,
        "Denied",
        super::denial(program, operation, required, granted, "HostEnforcement"),
    )
}

fn handle(value: &Value, data: u32) -> Option<u64> {
    let Value::Datum(datum) = value else {
        return None;
    };
    let [Value::Int(handle), ..] = datum.fields.as_slice() else {
        return None;
    };
    (datum.data == data && *handle > 0).then_some(*handle as u64)
}

fn identity(value: &Value, data: u32) -> Option<Identity> {
    let Value::Datum(datum) = value else {
        return None;
    };
    let [Value::Int(pid), Value::Int(start), Value::Str(token)] = datum.fields.as_slice() else {
        return None;
    };
    (datum.data == data).then(|| Identity {
        pid: *pid,
        start: *start,
        token: token.to_string(),
    })
}

fn stdio(value: &Value) -> Option<Stdio> {
    let Value::Datum(datum) = value else {
        return None;
    };
    match datum.ctor {
        0 => Some(Stdio::Inherit),
        1 => Some(Stdio::Piped),
        2 => Some(Stdio::Null),
        _ => None,
    }
}

fn strings(value: &Value) -> Option<Vec<String>> {
    let Value::List(items) = value else {
        return None;
    };
    items
        .iter()
        .map(|item| match item {
            Value::Str(text) => Some(text.to_string()),
            _ => None,
        })
        .collect()
}

fn command(value: &Value) -> Option<SpawnSpec> {
    let Value::Datum(command) = value else {
        return None;
    };
    let [
        Value::Str(exe),
        argv,
        Value::Str(cwd),
        Value::List(env),
        stdin,
        stdout,
        stderr,
    ] = command.fields.as_slice()
    else {
        return None;
    };
    let env = env
        .iter()
        .map(|entry| {
            let Value::Tuple(pair) = entry else {
                return None;
            };
            let [Value::Str(name), Value::Str(value)] = pair.as_slice() else {
                return None;
            };
            Some((name.to_string(), value.to_string()))
        })
        .collect::<Option<Vec<_>>>()?;
    Some(SpawnSpec {
        exe: exe.to_string(),
        argv: strings(argv)?,
        cwd: cwd.to_string(),
        env,
        stdin: stdio(stdin)?,
        stdout: stdio(stdout)?,
        stderr: stdio(stderr)?,
    })
}

impl Machine<'_> {
    fn process_runner(&mut self, values: &[Value]) -> Result<HostAction, Stuck> {
        let [Value::Capability(ValueCapability::Root(effects))] = values else {
            return Err(self.no_rule(Rule::PCap, "process.runner without Caps"));
        };
        let bound: Rc<[String]> = self
            .program
            .bounds
            .iter()
            .filter(|(effect, _)| effect == "process")
            .map(|(_, exe)| exe.clone())
            .collect::<Vec<_>>()
            .into();
        self.process.next_runner += 1;
        let restricted = !effects.iter().any(|effect| effect == "process") || !bound.is_empty();
        Ok(HostAction::Ready(done(Value::Capability(
            ValueCapability::Process(Capability::Runner {
                bound,
                restricted,
                id: self.process.next_runner,
                chain: Rc::default(),
            }),
        ))))
    }

    fn process_runner_parts<'a>(
        &self,
        value: &'a Value,
    ) -> Option<(&'a [String], bool, u64, &'a [usize])> {
        let Value::Capability(ValueCapability::Process(Capability::Runner {
            bound,
            restricted,
            id,
            chain,
        })) = value
        else {
            return None;
        };
        Some((bound, *restricted, *id, chain))
    }

    fn process_revoked(&self, chain: &[usize]) -> bool {
        chain.iter().any(|&id| self.revoked[id])
    }

    fn process_spawn(&mut self, values: &[Value]) -> Result<HostAction, Stuck> {
        let [runner, command_value] = values else {
            return Err(self.no_rule(Rule::PProcess, "process.spawn arguments"));
        };
        let Some((bound, restricted, runner_id, chain)) = self.process_runner_parts(runner) else {
            return Err(self.no_rule(Rule::PCap, "process.spawn without a runner"));
        };
        let Some(spec) = command(command_value) else {
            return Err(self.no_rule(Rule::PProcess, "process.spawn without a command"));
        };
        if self.process_revoked(chain) {
            return Ok(HostAction::Ready(denied(
                self.program,
                "process.spawn",
                "process",
                "nothing: it was revoked",
            )));
        }
        if restricted && !bound.iter().any(|exe| exe == &spec.exe) {
            let granted = if bound.is_empty() {
                "nothing".to_owned()
            } else {
                bound
                    .iter()
                    .map(|exe| format!("process:{exe}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            return Ok(HostAction::Ready(denied(
                self.program,
                &format!("process.spawn {:?}", spec.exe),
                &format!("process:{}", spec.exe),
                &granted,
            )));
        }
        self.fire(Rule::PDriver);
        let outcome = match self.driver.process(ProcRequest::Spawn(spec.clone())) {
            Ok(ProcReply::Spawned(spawned)) => {
                self.process.children.insert(
                    spawned.child,
                    Child {
                        runner: runner_id,
                        identity: None,
                    },
                );
                let stream = |handle: Option<u64>| Value::Int(handle.unwrap_or(0) as i64);
                let child = Value::Datum(Rc::new(Datum {
                    data: self.program.process.child,
                    ctor: 0,
                    fields: vec![
                        Value::Int(spawned.child as i64),
                        stream(spawned.stdin),
                        stream(spawned.stdout),
                        stream(spawned.stderr),
                    ],
                    tag: Some(self.fresh_tag()),
                }));
                ok(self.program, child)
            }
            Ok(_) => Outcome::Undefined("process.spawn answered without a child"),
            Err(error_value) => host_error(self.program, &error_value, &spec.exe),
        };
        Ok(HostAction::Ready(outcome))
    }

    fn process_take(&mut self, op: Op, values: &[Value]) -> Result<HostAction, Stuck> {
        let [Value::Datum(child)] = values else {
            return Err(self.no_rule(Rule::PProcess, "process.take without a child"));
        };
        if child.data != self.program.process.child || child.fields.len() != 4 {
            return Err(self.no_rule(Rule::PProcess, "process.take without child streams"));
        }
        let at = match op {
            Op::TakeStdin => 1,
            Op::TakeStdout => 2,
            _ => 3,
        };
        let Value::Int(stream) = &child.fields[at] else {
            return Err(self.no_rule(Rule::PProcess, "process.take without a stream handle"));
        };
        let mut fields = child.fields.clone();
        fields[at] = Value::Int(0);
        let kept = Value::Datum(Rc::new(Datum {
            data: child.data,
            ctor: child.ctor,
            fields,
            tag: child.tag,
        }));
        let value = if *stream == 0 {
            Value::datum(self.program.option, 1, vec![])
        } else {
            let pipe = Value::Datum(Rc::new(Datum {
                data: self.program.process.pipe,
                ctor: 0,
                fields: vec![Value::Int(*stream)],
                tag: Some(self.fresh_tag()),
            }));
            Value::datum(self.program.option, 0, vec![pipe])
        };
        Ok(HostAction::Ready(Outcome::Done {
            value,
            inout: vec![kept],
            rest: vec![],
        }))
    }

    fn process_named(&mut self, op: Op, values: &[Value]) -> Result<HostAction, Stuck> {
        let [runner, id_value] = values else {
            return Err(self.no_rule(Rule::PProcess, "process identity operation arguments"));
        };
        let Some((_, _, runner_id, chain)) = self.process_runner_parts(runner) else {
            return Err(self.no_rule(Rule::PCap, "process identity operation without a runner"));
        };
        let Some(id) = identity(id_value, self.program.process.identity) else {
            return Err(self.no_rule(
                Rule::PProcess,
                "process identity operation without an identity",
            ));
        };
        let name = if op == Op::Liveness {
            "process.liveness"
        } else {
            "process.terminate"
        };
        if self.process_revoked(chain) {
            return Ok(HostAction::Ready(denied(
                self.program,
                name,
                "process",
                "nothing: it was revoked",
            )));
        }
        if !self
            .process
            .children
            .values()
            .any(|child| child.runner == runner_id && child.identity.as_ref() == Some(&id))
        {
            return Ok(HostAction::Ready(denied(
                self.program,
                &format!("{name} pid {}", id.pid),
                "process",
                "only the processes this runner started",
            )));
        }
        self.fire(Rule::PDriver);
        let request = if op == Op::Liveness {
            ProcRequest::Liveness { id }
        } else {
            ProcRequest::Terminate { id }
        };
        let outcome = match (op, self.driver.process(request)) {
            (Op::Liveness, Ok(ProcReply::Liveness(found))) => {
                let variant = match found {
                    Liveness::Live => 0,
                    Liveness::Gone => 1,
                    Liveness::Mismatched => 2,
                    Liveness::Unavailable => 3,
                };
                ok(
                    self.program,
                    Value::datum(self.program.process.liveness, variant, vec![]),
                )
            }
            (Op::Terminate, Ok(ProcReply::Done)) => ok(self.program, Value::unit()),
            (_, Err(error_value)) if op == Op::Liveness => Outcome::Failed {
                fail: Fail::Panic(format!("process liveness failed: {error_value}")),
                rest: vec![],
            },
            (_, Err(error_value)) => host_error(self.program, &error_value, "terminate"),
            _ => Outcome::Undefined("process identity operation answered with wrong reply"),
        };
        Ok(HostAction::Ready(outcome))
    }

    pub(super) fn begin_process(&mut self, op: Op, values: &[Value]) -> Result<HostAction, Stuck> {
        match op {
            Op::Runner => self.process_runner(values),
            Op::Spawn => self.process_spawn(values),
            Op::TakeStdin | Op::TakeStdout | Op::TakeStderr => self.process_take(op, values),
            Op::Liveness | Op::Terminate => self.process_named(op, values),
            Op::Identity => {
                let [child] = values else {
                    return Err(self.no_rule(Rule::PProcess, "process.identity arguments"));
                };
                let Some(child) = handle(child, self.program.process.child) else {
                    return Err(self.no_rule(Rule::PProcess, "process.identity without child"));
                };
                self.fire(Rule::PDriver);
                let outcome = match self.driver.process(ProcRequest::Identity { child }) {
                    Ok(ProcReply::Identity(id)) => {
                        let Some(owner) = self.process.children.get_mut(&child) else {
                            return Err(self
                                .no_rule(Rule::PProcess, "process.identity on an unknown child"));
                        };
                        owner.identity = Some(id.clone());
                        done(Value::datum(
                            self.program.process.identity,
                            0,
                            vec![
                                Value::Int(id.pid),
                                Value::Int(id.start),
                                Value::str(&id.token),
                            ],
                        ))
                    }
                    Ok(_) => Outcome::Undefined("process.identity answered without identity"),
                    Err(error_value) => Outcome::Failed {
                        fail: Fail::Panic(format!("process identity failed: {error_value}")),
                        rest: vec![],
                    },
                };
                Ok(HostAction::Ready(outcome))
            }
            Op::Read | Op::Write | Op::Wait => {
                let Some(first) = values.first() else {
                    return Err(self.no_rule(Rule::PProcess, "process wait without resource"));
                };
                let data = if op == Op::Wait {
                    self.program.process.child
                } else {
                    self.program.process.pipe
                };
                let Some(resource) = handle(first, data) else {
                    return Err(self.no_rule(Rule::PProcess, "process wait without handle"));
                };
                let operation = match (op, values) {
                    (Op::Read, [_, Value::Int(max)]) if *max < 1 => {
                        return Ok(HostAction::Ready(Outcome::Failed {
                            fail: Fail::Panic("process.read needs max >= 1".to_owned()),
                            rest: vec![first.clone()],
                        }));
                    }
                    (Op::Read, [_, Value::Int(max)]) => HostOp::Read {
                        pipe: resource,
                        max: *max as u64,
                    },
                    (Op::Write, [_, Value::Bytes(bytes)]) if bytes.is_empty() => {
                        return Ok(HostAction::Ready(self.finish_process(
                            op,
                            values,
                            Ok(Reply::Count(0)),
                        )));
                    }
                    (Op::Write, [_, Value::Bytes(bytes)]) => HostOp::Write {
                        pipe: resource,
                        bytes: bytes.to_vec(),
                    },
                    (Op::Wait, [_]) => HostOp::Wait { child: resource },
                    _ => return Err(self.no_rule(Rule::PProcess, "process wait arguments")),
                };
                Ok(HostAction::Pending(operation))
            }
            Op::PipeRelease | Op::ChildRelease => {
                let [Value::Datum(resource)] = values else {
                    return Err(self.no_rule(Rule::PProcess, "process.close without resource"));
                };
                self.close_process(resource)?;
                Ok(HostAction::Ready(done(Value::unit())))
            }
        }
    }

    pub(super) fn finish_process(
        &mut self,
        op: Op,
        values: &[Value],
        reply: io::Result<Reply>,
    ) -> Outcome {
        let Some(first) = values.first() else {
            return Outcome::Undefined("process completion without resource");
        };
        let outcome = match (op, reply) {
            (Op::Read, Ok(Reply::Bytes(bytes))) => ok(self.program, Value::Bytes(Rc::new(bytes))),
            (Op::Write, Ok(Reply::Count(count))) => ok(self.program, Value::Int(count as i64)),
            (Op::Wait, Ok(Reply::Exit(exit))) => {
                let (variant, code) = match exit {
                    ExitStatus::Exited(code) => (0, code),
                    ExitStatus::Signaled(code) => (1, code),
                };
                ok(
                    self.program,
                    Value::datum(self.program.process.status, variant, vec![Value::Int(code)]),
                )
            }
            (Op::Read, Err(error_value)) => host_error(self.program, &error_value, "read"),
            (Op::Write, Err(error_value)) => host_error(self.program, &error_value, "write"),
            (Op::Wait, Err(error_value)) => host_error(self.program, &error_value, "wait"),
            _ => Outcome::Undefined("process wait answered with wrong reply"),
        };
        match outcome {
            Outcome::Done {
                value,
                mut inout,
                mut rest,
            } => {
                if op == Op::Wait {
                    rest.push(first.clone());
                } else {
                    inout.push(first.clone());
                }
                Outcome::Done { value, inout, rest }
            }
            Outcome::Failed { fail, mut rest } => {
                rest.push(first.clone());
                Outcome::Failed { fail, rest }
            }
            other => other,
        }
    }

    pub(super) fn close_process(&mut self, datum: &Datum) -> Stepped {
        let Some(tag) = datum.tag else {
            return Err(self.no_rule(Rule::RClean, "process resource without a live owner"));
        };
        let count = if datum.data == self.program.process.child {
            4
        } else if datum.data == self.program.process.pipe {
            1
        } else {
            return Err(self.no_rule(Rule::RClean, "unknown process resource"));
        };
        if datum.fields.len() != count
            || datum
                .fields
                .iter()
                .any(|field| !matches!(field, Value::Int(_)))
        {
            return Err(self.no_rule(Rule::RClean, "process resource without handles"));
        }
        self.retire(tag)?;
        if count == 4 {
            let Value::Int(child) = &datum.fields[0] else {
                unreachable!()
            };
            self.process.children.remove(&(*child as u64));
        }
        for field in &datum.fields {
            let Value::Int(handle) = field else {
                unreachable!()
            };
            if *handle != 0 {
                self.fire(Rule::PDriver);
                let _ = self.driver.process(ProcRequest::Close {
                    handle: *handle as u64,
                });
            }
        }
        Ok(())
    }
}
