use crate::authority::Enforcer;
use std::io;

use crate::interp::Panic;
use crate::interp::value::{HostValue, Value, WzBytes};
use crate::runtime::host::{
    ExitStatus, HostOp, Identity, Liveness, ProcReply, ProcRequest, Reply, SpawnSpec, Stdio,
};
use wizir::builtin::{Builtin, CapOp};
use wizir::ids::ModuleId;
use wizir::prelude::{IDENTITY, LIVENESS, PROCESS_ERROR, STATUS};
use wizir::span::Span;

use super::capabilities::{Denial, field, int, items, root_bounds, root_grants, text};
use super::{BuiltinArgs, BuiltinFailure, BuiltinSuccess, Host, Outcome, RawOutcome};

const DENIED: u32 = 4;

/// A builtin that parks its task on a host operation instead of returning at once.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum WaitKind {
    Sleep {
        at: usize,
    },
    Stdin {
        count_at: Option<usize>,
        until_at: Option<usize>,
        console: bool,
    },
    Read,
    Write,
    Wait,
    Net(CapOp),
}

pub fn wait_kind(kind: Builtin) -> Option<WaitKind> {
    match kind {
        Builtin::TimeSleepMs => Some(WaitKind::Sleep { at: 0 }),
        Builtin::Cap(CapOp::TimeSleep) => Some(WaitKind::Sleep { at: 1 }),
        Builtin::IoReadLine => Some(WaitKind::Stdin {
            count_at: None,
            until_at: None,
            console: false,
        }),
        Builtin::IoReadBytes => Some(WaitKind::Stdin {
            count_at: Some(0),
            until_at: None,
            console: false,
        }),
        Builtin::IoReadUntil => Some(WaitKind::Stdin {
            count_at: Some(1),
            until_at: Some(0),
            console: false,
        }),
        Builtin::Cap(CapOp::IoReadLine) => Some(WaitKind::Stdin {
            count_at: None,
            until_at: None,
            console: true,
        }),
        Builtin::Cap(CapOp::IoReadBytes) => Some(WaitKind::Stdin {
            count_at: Some(1),
            until_at: None,
            console: true,
        }),
        Builtin::Cap(CapOp::IoReadUntil) => Some(WaitKind::Stdin {
            count_at: Some(2),
            until_at: Some(1),
            console: true,
        }),
        Builtin::Cap(CapOp::ProcRead) => Some(WaitKind::Read),
        Builtin::Cap(CapOp::ProcWrite) => Some(WaitKind::Write),
        Builtin::Cap(CapOp::ProcWait) => Some(WaitKind::Wait),
        Builtin::Cap(
            op @ (CapOp::NetConnect
            | CapOp::NetListen
            | CapOp::NetAccept
            | CapOp::NetRead
            | CapOp::NetWrite),
        ) => Some(WaitKind::Net(op)),
        _ => None,
    }
}

/// What a parking call does first: submit an operation, or finish with a result the host need not produce.
#[derive(Debug)]
pub enum Prepared {
    Submit(HostOp),
    Done(io::Result<Reply>),
}

fn stdio(value: &Value) -> Stdio {
    let Some((_, variant)) = value.variant_of() else {
        unreachable!("a checked process.Stdio")
    };
    match variant {
        0 => Stdio::Inherit,
        1 => Stdio::Piped,
        _ => Stdio::Null,
    }
}

fn status(exit: ExitStatus) -> Value {
    let (variant, code) = match exit {
        ExitStatus::Exited(code) => (0, code),
        ExitStatus::Signaled(signal) => (1, signal),
    };
    Value::new_enum(STATUS, variant, [Value::Int(code)])
}

impl dyn Host + '_ {
    fn process_error(&self, error: &io::Error, what: &str) -> Value {
        let (variant, detail) = match error.kind() {
            io::ErrorKind::NotFound => (0, what.to_string()),
            io::ErrorKind::PermissionDenied => (1, what.to_string()),
            io::ErrorKind::Unsupported => (5, what.to_string()),
            _ => (2, format!("{what}: {error}")),
        };
        self.err_value(Value::new_enum(
            PROCESS_ERROR,
            variant,
            [Value::str(detail)],
        ))
    }

    fn close_handle(&mut self, handle: u64) {
        if handle != 0 {
            let _ = self.driver().process(ProcRequest::Close { handle });
        }
    }

    pub(super) fn process_builtin(
        &mut self,
        op: CapOp,
        args: &mut BuiltinArgs,
        module: ModuleId,
        span: Span,
    ) -> RawOutcome {
        use CapOp as C;
        let plain = |value: Value| Ok((value, None));
        match op {
            C::ProcRunner => {
                self.narrowed_from_root("process.Runner", "process", None, "process.runner");
                plain(self.runner(args))
            }
            C::ProcSpawn => plain(self.spawn(args)),
            C::ProcTakeStdin | C::ProcTakeStdout | C::ProcTakeStderr => {
                let at = match op {
                    C::ProcTakeStdin => 0,
                    C::ProcTakeStdout => 1,
                    _ => 2,
                };
                let HostValue::Child { handle, pipes } = args[0].held() else {
                    unreachable!("a checked process.Child")
                };
                let mut pipes = *pipes;
                let Some(pipe) = pipes[at].take() else {
                    return Ok((self.none_value(), Some(args.swap_remove(0))));
                };
                let child = Value::hold(HostValue::Child {
                    handle: *handle,
                    pipes,
                });
                args.swap_remove(0);
                Ok((
                    self.some_value(Value::hold(HostValue::Pipe(pipe))),
                    Some(child),
                ))
            }
            C::ProcIdentity => {
                let HostValue::Child { handle: child, .. } = args[0].held() else {
                    unreachable!("a checked process.Child")
                };
                let child = *child;
                match self.driver().process(ProcRequest::Identity { child }) {
                    Ok(ProcReply::Identity(id)) => {
                        self.capability_state()
                            .named(child, id.pid, id.start, id.token.clone());
                        plain(Value::new_struct(
                            IDENTITY,
                            [
                                Value::Int(id.pid),
                                Value::Int(id.start),
                                Value::str(id.token),
                            ],
                        ))
                    }
                    Ok(_) => unreachable!("an identity request answers an identity"),
                    Err(error) => Err(self.panic_at(
                        module,
                        span,
                        format!("process identity failed: {error}"),
                    )),
                }
            }
            C::ProcLiveness | C::ProcTerminate => self.named_process(op, args, module, span),
            C::PipeRelease => {
                let HostValue::Pipe(handle) = args[0].held() else {
                    unreachable!("a checked process.Pipe")
                };
                let handle = *handle;
                args.swap_remove(0);
                self.close_handle(handle);
                plain(Value::unit())
            }
            C::ChildRelease => {
                let HostValue::Child { handle, pipes } = args[0].held() else {
                    unreachable!("a checked process.Child")
                };
                let (handle, pipes) = (*handle, *pipes);
                args.swap_remove(0);
                self.capability_state().forget_child(handle);
                self.close_handle(handle);
                for pipe in pipes.into_iter().flatten() {
                    self.close_handle(pipe);
                }
                plain(Value::unit())
            }
            _ => unreachable!("a process operation"),
        }
    }

    /// `liveness` and `terminate` act only on the identity of a live child this runner started.
    fn named_process(
        &mut self,
        op: CapOp,
        args: &BuiltinArgs,
        module: ModuleId,
        span: Span,
    ) -> RawOutcome {
        let HostValue::Runner { id: runner, .. } = args[0].held() else {
            unreachable!("a checked process.Runner")
        };
        let runner = *runner;
        let id = Identity {
            pid: int(field(&args[1], 0)),
            start: int(field(&args[1], 1)),
            token: text(field(&args[1], 2)).to_string(),
        };
        let operation = if matches!(op, CapOp::ProcLiveness) {
            "process.liveness"
        } else {
            "process.terminate"
        };
        if !self
            .capability_state()
            .started_by(runner, id.pid, id.start, &id.token)
        {
            let denial = Denial {
                capability: "process.Runner",
                operation: format!("{operation} pid {}", id.pid),
                required: "process".to_string(),
                granted: "only the processes this runner started".to_string(),
                enforcer: Enforcer::HostEnforcement,
            };
            return Ok((self.denial_value(PROCESS_ERROR, DENIED, denial), None));
        }
        if matches!(op, CapOp::ProcLiveness) {
            let liveness = match self.driver().process(ProcRequest::Liveness { id }) {
                Ok(ProcReply::Liveness(found)) => found,
                Ok(_) => unreachable!("a liveness request answers a liveness"),
                Err(error) => {
                    return Err(self.panic_at(
                        module,
                        span,
                        format!("process liveness failed: {error}"),
                    ));
                }
            };
            let found = Value::new_enum(
                LIVENESS,
                match liveness {
                    Liveness::Live => 0,
                    Liveness::Gone => 1,
                    Liveness::Mismatched => 2,
                    Liveness::Unavailable => 3,
                },
                [],
            );
            Ok((self.ok_value(found), None))
        } else {
            let outcome = match self.driver().process(ProcRequest::Terminate { id }) {
                Ok(_) => self.ok_value(Value::unit()),
                Err(error) => self.process_error(&error, "terminate"),
            };
            Ok((outcome, None))
        }
    }

    fn runner(&mut self, args: &BuiltinArgs) -> Value {
        let granted = root_grants(&args[0]).any(|effect| effect == "process");
        let exes: Vec<String> = root_bounds(&args[0], "process")
            .map(str::to_string)
            .collect();
        let identity = self.capability_state().mint_runner();
        Value::hold(HostValue::Runner {
            exes: (!granted || !exes.is_empty()).then_some(exes),
            id: identity,
        })
    }

    fn spawn(&mut self, args: &BuiltinArgs) -> Value {
        let runner = &args[0];
        let command = &args[1];
        let exe = text(field(command, 0)).to_string();
        let HostValue::Runner { exes, id } = runner.held() else {
            unreachable!("a checked process.Runner")
        };
        if exes.as_ref().is_some_and(|exes| !exes.contains(&exe)) {
            let held = exes
                .as_ref()
                .into_iter()
                .flatten()
                .map(|exe| format!("process:{exe}"))
                .collect::<Vec<_>>();
            return self.denial_value(
                PROCESS_ERROR,
                DENIED,
                Denial {
                    capability: "process.Runner",
                    operation: format!("process.spawn {exe:?}"),
                    required: format!("process:{exe}"),
                    granted: if held.is_empty() {
                        "nothing".to_string()
                    } else {
                        held.join(", ")
                    },
                    enforcer: Enforcer::HostEnforcement,
                },
            );
        }
        let pairs = |value: &Value| -> Vec<(String, String)> {
            items(value)
                .iter()
                .map(|entry| {
                    let Value::Tuple(pair) = entry else {
                        unreachable!("a checked (String, String)")
                    };
                    (text(&pair[0]).to_string(), text(&pair[1]).to_string())
                })
                .collect()
        };
        let spec = SpawnSpec {
            exe: exe.clone(),
            argv: items(field(command, 1))
                .iter()
                .map(|a| text(a).to_string())
                .collect(),
            cwd: text(field(command, 2)).to_string(),
            env: pairs(field(command, 3)),
            stdin: stdio(field(command, 4)),
            stdout: stdio(field(command, 5)),
            stderr: stdio(field(command, 6)),
        };
        match self.driver().process(ProcRequest::Spawn(spec)) {
            Ok(ProcReply::Spawned(spawned)) => {
                self.capability_state().spawned(spawned.child, *id);
                self.ok_value(Value::hold(HostValue::Child {
                    handle: spawned.child,
                    pipes: [spawned.stdin, spawned.stdout, spawned.stderr],
                }))
            }
            Ok(_) => unreachable!("a spawn request answers a spawn"),
            Err(error) => self.process_error(&error, &exe),
        }
    }

    fn sleep_op(&self, ms: i64, module: ModuleId, span: Span) -> Result<HostOp, Box<Panic>> {
        if ms < 0 {
            return Err(self.panic_at(module, span, "sleep_ms needs a duration >= 0"));
        }
        Ok(HostOp::Sleep { ms: ms as u64 })
    }

    /// A sleep on a machine with no scheduler: the calling thread waits.
    pub(super) fn sleep_blocking(&mut self, ms: i64, module: ModuleId, span: Span) -> RawOutcome {
        let op = self.sleep_op(ms, module, span)?;
        crate::runtime::block_on(self.driver(), op)
            .map_err(|error| self.panic_at(module, span, format!("sleep failed: {error}")))?;
        Ok((Value::unit(), None))
    }

    /// Checks a parking call's arguments and chooses its first step; the caller submits and parks.
    pub fn begin_wait(
        &mut self,
        kind: WaitKind,
        args: &[Value],
        module: ModuleId,
        span: Span,
    ) -> Result<Prepared, Box<Panic>> {
        Ok(match kind {
            WaitKind::Sleep { at } => {
                let Value::Int(ms) = args[at] else {
                    unreachable!("a checked Int duration")
                };
                Prepared::Submit(self.sleep_op(ms, module, span)?)
            }
            WaitKind::Stdin {
                count_at,
                until_at,
                console,
            } => {
                if console {
                    self.driver().through("io.Console");
                }
                let count = match count_at {
                    Some(at) => {
                        let Value::Int(count) = args[at] else {
                            unreachable!("a checked Int count")
                        };
                        if count < 0 {
                            let name = if until_at.is_some() {
                                "read_until"
                            } else {
                                "read_bytes"
                            };
                            return Err(self.panic_at(
                                module,
                                span,
                                format!("{name} count {count} is negative"),
                            ));
                        }
                        count as u64
                    }
                    None => 0,
                };
                let until = until_at.map(|at| args[at].as_byte());
                Prepared::Submit(HostOp::Stdin {
                    count,
                    until,
                    line: count_at.is_none(),
                })
            }
            WaitKind::Read => {
                let Value::Int(max) = args[1] else {
                    unreachable!("a checked Int length")
                };
                if max < 1 {
                    return Err(self.panic_at(module, span, "process.read needs max >= 1"));
                }
                Prepared::Submit(HostOp::Read {
                    pipe: match args[0].held() {
                        HostValue::Pipe(handle) => *handle,
                        _ => unreachable!("a checked process.Pipe"),
                    },
                    max: max as u64,
                })
            }
            WaitKind::Write => {
                let Value::Bytes(bytes) = &args[1] else {
                    unreachable!("a checked Bytes argument")
                };
                if bytes.as_slice().is_empty() {
                    return Ok(Prepared::Done(Ok(Reply::Count(0))));
                }
                Prepared::Submit(HostOp::Write {
                    pipe: match args[0].held() {
                        HostValue::Pipe(handle) => *handle,
                        _ => unreachable!("a checked process.Pipe"),
                    },
                    bytes: bytes.as_slice().to_vec(),
                })
            }
            WaitKind::Wait => Prepared::Submit(HostOp::Wait {
                child: match args[0].held() {
                    HostValue::Child { handle, .. } => *handle,
                    _ => unreachable!("a checked process.Child"),
                },
            }),
            WaitKind::Net(op) => self.begin_net(op, args, module, span)?,
        })
    }

    /// Turns a parking call's result into the builtin's outcome, as `builtin` does for one that never parked.
    pub fn end_wait(
        &mut self,
        kind: WaitKind,
        args: Vec<Value>,
        retain: &[bool],
        result: io::Result<Reply>,
        module: ModuleId,
        span: Span,
    ) -> Outcome {
        self.driver()
            .observation_site(Some(crate::runtime::observations::SourceSite {
                module: module.0,
                span,
                body: None,
                pc: None,
            }));
        let mut owned = BuiltinArgs::new(args, retain);
        let outcome = match self.waited(kind, &mut owned, result, module, span) {
            Ok((value, writeback)) => Ok(BuiltinSuccess {
                value,
                writeback,
                owned: owned.retained(retain),
            }),
            Err(panic) => Err(BuiltinFailure {
                panic,
                owned: owned.retained(retain),
            }),
        };
        self.driver().observation_site(None);
        outcome
    }

    fn waited(
        &mut self,
        kind: WaitKind,
        args: &mut BuiltinArgs,
        result: io::Result<Reply>,
        module: ModuleId,
        span: Span,
    ) -> RawOutcome {
        Ok(match (kind, result) {
            (WaitKind::Sleep { .. }, Ok(_)) => (Value::unit(), None),
            (WaitKind::Sleep { .. }, Err(error)) => {
                return Err(self.panic_at(module, span, format!("sleep failed: {error}")));
            }
            (WaitKind::Stdin { count_at: None, .. }, Ok(Reply::Stdin(bytes))) => {
                return self.line_read(Ok(bytes), module, span);
            }
            (
                WaitKind::Stdin {
                    count_at: Some(_), ..
                },
                Ok(Reply::Stdin(bytes)),
            ) => {
                let value = bytes.map(|bytes| Value::Bytes(WzBytes::new(bytes)));
                (self.option_value(value), None)
            }
            (WaitKind::Stdin { .. }, Err(error)) => {
                return self.line_read(Err(error), module, span);
            }
            (WaitKind::Read, Ok(Reply::Bytes(bytes))) => (
                self.ok_value(Value::Bytes(WzBytes::new(bytes))),
                Some(args.swap_remove(0)),
            ),
            (WaitKind::Read, Err(error)) => (
                self.process_error(&error, "read"),
                Some(args.swap_remove(0)),
            ),
            (WaitKind::Write, Ok(Reply::Count(count))) => (
                self.ok_value(Value::Int(count as i64)),
                Some(args.swap_remove(0)),
            ),
            (WaitKind::Write, Err(error)) => (
                self.process_error(&error, "write"),
                Some(args.swap_remove(0)),
            ),
            (WaitKind::Wait, Ok(Reply::Exit(exit))) => (self.ok_value(status(exit)), None),
            (WaitKind::Wait, Err(error)) => (self.process_error(&error, "wait"), None),
            (WaitKind::Net(op), result) => self.ended_net(op, args, result),
            (kind, Ok(reply)) => unreachable!("{kind:?} cannot complete with {reply:?}"),
        })
    }
}
