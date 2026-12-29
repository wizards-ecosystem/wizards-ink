use std::io;
use std::net::{IpAddr, Ipv6Addr};
use std::rc::Rc;

use super::{HostAction, Machine, Stepped, Stuck};
use crate::host::{HostOp, NetRequest, Reply};
use crate::prim::{Fail, Outcome};
use crate::rule::Rule;
use crate::term::Program;
use crate::value::{Capability as Sealed, Datum, Value};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Op {
    Host,
    Name,
    Connect,
    Listen,
    Accept,
    Read,
    Write,
    Shutdown,
    LocalPort,
    ListenerRelease,
    SocketRelease,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Grant {
    name: String,
    connect: Option<Rc<[u16]>>,
    private_ports: Rc<[Option<u16>]>,
    listen: Option<Rc<[u16]>>,
    chain: Rc<[usize]>,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Capability {
    Host(Rc<Grant>),
    Listener {
        handle: u64,
        port: u16,
        chain: Rc<[usize]>,
    },
    Socket {
        handle: u64,
        chain: Rc<[usize]>,
    },
}

impl Capability {
    pub(super) fn chain_mut(&mut self) -> Option<&mut Rc<[usize]>> {
        match self {
            Self::Host(grant) => Some(&mut Rc::make_mut(grant).chain),
            Self::Listener { .. } | Self::Socket { .. } => None,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Types {
    pub socket: u32,
    pub listener: u32,
    pub error: u32,
}

fn done(value: Value, inout: Vec<Value>) -> Outcome {
    Outcome::Done {
        value,
        inout,
        rest: vec![],
    }
}

fn result(program: &Program, value: Value, inout: Vec<Value>) -> Outcome {
    done(Value::datum(program.result, 0, vec![value]), inout)
}

fn error(program: &Program, name: &str, payload: Value, inout: Vec<Value>) -> Outcome {
    let Some(ctor) = program.data[program.net.error as usize]
        .ctors
        .iter()
        .position(|ctor| &*ctor.name == name)
    else {
        return Outcome::Undefined("missing member of net.Error");
    };
    let error = Value::datum(program.net.error, ctor as u32, vec![payload]);
    done(Value::datum(program.result, 1, vec![error]), inout)
}

fn denied(
    program: &Program,
    operation: &str,
    required: &str,
    granted: &str,
    inout: Vec<Value>,
) -> Outcome {
    error(
        program,
        "Denied",
        super::denial(program, operation, required, granted, "HostEnforcement"),
        inout,
    )
}

fn rights(connect: bool, listen: bool) -> &'static str {
    match (connect, listen) {
        (true, true) => "net.connect, net.listen",
        (true, false) => "net.connect",
        (false, true) => "net.listen",
        (false, false) => "nothing",
    }
}

fn host_name(name: &str) -> String {
    if let Some(inner) = name
        .strip_prefix('[')
        .and_then(|name| name.strip_suffix(']'))
        && let Ok(address) = inner.parse::<Ipv6Addr>()
    {
        return address.to_string();
    }
    name.parse::<IpAddr>()
        .map_or_else(|_| name.to_ascii_lowercase(), |address| address.to_string())
}

fn valid_host(name: &str) -> bool {
    name.parse::<IpAddr>().is_ok()
        || (!name.is_empty()
            && name.len() <= 253
            && name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_')))
}

fn bound(target: &str) -> Option<(String, Option<u16>, bool)> {
    if let Some(inner) = target.strip_prefix('[') {
        let (host, rest) = inner.split_once(']')?;
        let address = host.parse::<IpAddr>().ok()?;
        let port = if rest.is_empty() {
            None
        } else {
            Some(rest.strip_prefix(':')?.parse().ok()?)
        };
        return Some((address.to_string(), port, false));
    }
    if let Ok(address) = target.parse::<IpAddr>() {
        return Some((address.to_string(), None, false));
    }
    let (host, port) = match target.split_once(':') {
        Some((host, port)) => (host, Some(port.parse().ok()?)),
        None => (target, None),
    };
    if let Some(name) = host.strip_prefix("private@") {
        return (valid_host(name) && name.parse::<IpAddr>().is_err())
            .then(|| (host_name(name), port, true));
    }
    valid_host(host).then(|| (host_name(host), port, false))
}

fn granted(program: &Program, effect: &str, name: &str, listening: bool) -> Option<Rc<[u16]>> {
    if !program
        .root
        .iter()
        .any(|held| held == effect || held == "net")
    {
        return None;
    }
    let scoped: Vec<_> = program
        .bounds
        .iter()
        .filter(|(right, _)| right == effect)
        .collect();
    if scoped.is_empty() || (!listening && scoped.iter().any(|(_, target)| target == "*")) {
        return Some(Rc::default());
    }
    let matching: Vec<_> = scoped
        .iter()
        .filter_map(|(_, target)| bound(target))
        .filter(|(host, port, private)| {
            host == name && (!listening || (!private && port.is_some()))
        })
        .map(|(_, port, _)| port)
        .collect();
    if matching.is_empty() {
        return None;
    }
    if matching.contains(&None) {
        Some(Rc::default())
    } else {
        Some(matching.into_iter().flatten().collect::<Vec<_>>().into())
    }
}

fn private_ports(program: &Program, name: &str) -> Rc<[Option<u16>]> {
    program
        .bounds
        .iter()
        .filter(|(effect, _)| effect == "net.connect")
        .filter_map(|(_, target)| bound(target))
        .filter(|(host, _, private)| *private && host == name)
        .map(|(_, port, _)| port)
        .collect::<Vec<_>>()
        .into()
}

fn admits(ports: &[u16], port: u16) -> bool {
    ports.is_empty() || ports.contains(&port)
}

fn socket(value: &Value, data: u32) -> Option<(u64, &Rc<[usize]>)> {
    let Value::Datum(datum) = value else {
        return None;
    };
    if datum.data != data {
        return None;
    }
    let [Value::Capability(Sealed::Net(Capability::Socket { handle, chain }))] =
        datum.fields.as_slice()
    else {
        return None;
    };
    Some((*handle, chain))
}

fn listener(value: &Value, data: u32) -> Option<(u64, u16, &Rc<[usize]>)> {
    let Value::Datum(datum) = value else {
        return None;
    };
    if datum.data != data {
        return None;
    }
    let [
        Value::Capability(Sealed::Net(Capability::Listener {
            handle,
            port,
            chain,
        })),
    ] = datum.fields.as_slice()
    else {
        return None;
    };
    Some((*handle, *port, chain))
}

fn io_error(program: &Program, operation: &str, cause: &io::Error, inout: Vec<Value>) -> Outcome {
    let (name, detail) = match cause.kind() {
        io::ErrorKind::NotFound => ("NotFound", cause.to_string()),
        io::ErrorKind::ConnectionRefused => ("Refused", operation.to_string()),
        io::ErrorKind::TimedOut => ("TimedOut", operation.to_string()),
        io::ErrorKind::InvalidInput => ("Invalid", cause.to_string()),
        _ => ("Other", format!("{operation}: {cause}")),
    };
    error(program, name, Value::str(&detail), inout)
}

impl Machine<'_> {
    fn net_host(&self, values: &[Value]) -> Outcome {
        match values {
            [
                Value::Capability(Sealed::Root(effects)),
                Value::Str(spelling),
            ] => {
                let name = host_name(spelling);
                if !valid_host(&name) {
                    return error(
                        self.program,
                        "Invalid",
                        Value::str(&format!("{name:?} is not a host name")),
                        vec![],
                    );
                }
                let connect = granted(self.program, "net.connect", &name, false);
                let private_ports = private_ports(self.program, &name);
                let listen = granted(self.program, "net.listen", &name, true);
                if connect.is_none() && listen.is_none() {
                    let mut limits = Vec::new();
                    let held = ["net.connect", "net.listen"].map(|right| {
                        let present = effects
                            .iter()
                            .any(|effect| effect == right || effect == "net");
                        if present {
                            limits.extend(
                                self.program
                                    .bounds
                                    .iter()
                                    .filter(|(effect, _)| effect == right)
                                    .map(|(_, target)| format!("{right}:{target}")),
                            );
                        }
                        present
                    });
                    let granted = if limits.is_empty() {
                        rights(held[0], held[1]).to_owned()
                    } else {
                        limits.join(", ")
                    };
                    return denied(
                        self.program,
                        &format!("net.host {name:?}"),
                        &format!("net:{name}"),
                        &granted,
                        vec![],
                    );
                }
                result(
                    self.program,
                    Value::Capability(Sealed::Net(Capability::Host(Rc::new(Grant {
                        name,
                        connect,
                        private_ports,
                        listen,
                        chain: Rc::default(),
                    })))),
                    vec![],
                )
            }
            [
                Value::Capability(Sealed::Net(Capability::Host(grant))),
                Value::Int(requested),
            ] => {
                let Grant {
                    name,
                    connect,
                    private_ports,
                    listen,
                    chain,
                } = grant.as_ref();
                let Ok(port) = u16::try_from(*requested) else {
                    return error(
                        self.program,
                        "Invalid",
                        Value::str(&format!("{requested} is not a port")),
                        vec![],
                    );
                };
                let narrowed_connect = connect
                    .as_ref()
                    .filter(|ports| admits(ports, port))
                    .map(|_| Rc::from([port]));
                let narrowed_listen = listen
                    .as_ref()
                    .filter(|ports| admits(ports, port))
                    .map(|_| Rc::from([port]));
                let operation = format!("net.host {name:?} port {port}");
                if self.is_revoked(chain) {
                    return denied(
                        self.program,
                        &operation,
                        "nothing",
                        "nothing: it was revoked",
                        vec![],
                    );
                }
                if narrowed_connect.is_none() && narrowed_listen.is_none() {
                    let mut ports = connect
                        .iter()
                        .chain(listen)
                        .flat_map(|list| list.iter().copied())
                        .collect::<Vec<_>>();
                    ports.sort_unstable();
                    ports.dedup();
                    return denied(
                        self.program,
                        &operation,
                        &format!("port {port}"),
                        &format!("ports {ports:?}"),
                        vec![],
                    );
                }
                result(
                    self.program,
                    Value::Capability(Sealed::Net(Capability::Host(Rc::new(Grant {
                        name: name.clone(),
                        connect: narrowed_connect,
                        private_ports: private_ports
                            .iter()
                            .filter(|allowed| allowed.is_none_or(|allowed| allowed == port))
                            .map(|_| Some(port))
                            .collect::<Vec<_>>()
                            .into(),
                        listen: narrowed_listen,
                        chain: Rc::clone(chain),
                    })))),
                    vec![],
                )
            }
            _ => Outcome::Undefined("net.host without a root or host"),
        }
    }

    pub(super) fn begin_net(&mut self, op: Op, values: &[Value]) -> Result<HostAction, Stuck> {
        let ready = |outcome| Ok(HostAction::Ready(outcome));
        match (op, values) {
            (Op::Host, _) => ready(self.net_host(values)),
            (Op::Name, [Value::Capability(Sealed::Net(Capability::Host(grant)))]) => {
                ready(done(Value::str(&grant.name), vec![]))
            }
            (
                Op::Connect | Op::Listen,
                [
                    Value::Capability(Sealed::Net(Capability::Host(grant))),
                    Value::Int(requested),
                ],
            ) => {
                let Grant {
                    name,
                    connect,
                    private_ports,
                    listen,
                    chain,
                } = grant.as_ref();
                let effect = if op == Op::Connect {
                    "net.connect"
                } else {
                    "net.listen"
                };
                let ports = if op == Op::Connect { connect } else { listen };
                let operation = if op == Op::Connect {
                    format!("{effect} {name}")
                } else {
                    format!("{effect} {name}:{requested}")
                };
                if self.is_revoked(chain) {
                    return ready(denied(
                        self.program,
                        &operation,
                        effect,
                        "nothing: it was revoked",
                        vec![],
                    ));
                }
                let Some(ports) = ports else {
                    return ready(denied(
                        self.program,
                        &operation,
                        effect,
                        rights(connect.is_some(), listen.is_some()),
                        vec![],
                    ));
                };
                let port = u16::try_from(*requested).ok();
                if !ports.is_empty() && !port.is_some_and(|value| ports.contains(&value)) {
                    return ready(denied(
                        self.program,
                        &operation,
                        &format!("port {requested}"),
                        &format!("ports {ports:?}"),
                        vec![],
                    ));
                }
                let Some(port) = port.filter(|port| op != Op::Connect || *port != 0) else {
                    let suffix = if op == Op::Connect {
                        " to connect to"
                    } else {
                        ""
                    };
                    return ready(error(
                        self.program,
                        "Invalid",
                        Value::str(&format!("{requested} is not a port{suffix}")),
                        vec![],
                    ));
                };
                Ok(HostAction::Pending(if op == Op::Connect {
                    HostOp::Connect {
                        host: name.clone(),
                        port,
                        private: private_ports
                            .iter()
                            .any(|allowed| allowed.is_none_or(|allowed| allowed == port)),
                    }
                } else {
                    HostOp::Listen {
                        host: name.clone(),
                        port,
                    }
                }))
            }
            (Op::LocalPort, [value]) => match listener(value, self.program.net.listener) {
                Some((_, port, _)) => ready(done(Value::Int(i64::from(port)), vec![])),
                None => Err(self.no_rule(Rule::PNet, "net.local_port without a listener")),
            },
            (Op::Accept, [value]) => match listener(value, self.program.net.listener) {
                Some((_, _, chain)) if self.is_revoked(chain) => ready(denied(
                    self.program,
                    "net.accept",
                    "net.accept",
                    "nothing: it was revoked",
                    vec![value.clone()],
                )),
                Some((handle, _, _)) => {
                    Ok(HostAction::Pending(HostOp::Accept { listener: handle }))
                }
                None => Err(self.no_rule(Rule::PNet, "net.accept without a listener")),
            },
            (Op::Read, [value, Value::Int(max)]) => match socket(value, self.program.net.socket) {
                Some((_, chain)) if self.is_revoked(chain) => ready(denied(
                    self.program,
                    "net.read",
                    "net.read",
                    "nothing: it was revoked",
                    vec![value.clone()],
                )),
                Some(_) if *max < 1 => ready(Outcome::Failed {
                    fail: Fail::Panic("net.read needs max >= 1".to_string()),
                    rest: vec![value.clone()],
                }),
                Some((handle, _)) => Ok(HostAction::Pending(HostOp::Recv {
                    socket: handle,
                    max: *max as u64,
                })),
                None => Err(self.no_rule(Rule::PNet, "net.read without a socket")),
            },
            (Op::Write, [value, Value::Bytes(bytes)]) => {
                match socket(value, self.program.net.socket) {
                    Some((_, chain)) if self.is_revoked(chain) => ready(denied(
                        self.program,
                        "net.write",
                        "net.write",
                        "nothing: it was revoked",
                        vec![value.clone()],
                    )),
                    Some(_) if bytes.is_empty() => {
                        ready(result(self.program, Value::Int(0), vec![value.clone()]))
                    }
                    Some((handle, _)) => Ok(HostAction::Pending(HostOp::Send {
                        socket: handle,
                        bytes: bytes.to_vec(),
                    })),
                    None => Err(self.no_rule(Rule::PNet, "net.write without a socket")),
                }
            }
            (Op::Shutdown, [value]) => match socket(value, self.program.net.socket) {
                Some((_, chain)) if self.is_revoked(chain) => ready(denied(
                    self.program,
                    "net.shutdown_write",
                    "net.shutdown_write",
                    "nothing: it was revoked",
                    vec![value.clone()],
                )),
                Some((handle, _)) => {
                    self.fire(Rule::PDriver);
                    ready(
                        match self.driver.network(NetRequest::Shutdown { socket: handle }) {
                            Ok(()) => result(self.program, Value::unit(), vec![value.clone()]),
                            Err(cause) => io_error(
                                self.program,
                                "net.shutdown_write",
                                &cause,
                                vec![value.clone()],
                            ),
                        },
                    )
                }
                None => Err(self.no_rule(Rule::PNet, "net.shutdown_write without a socket")),
            },
            (Op::ListenerRelease | Op::SocketRelease, [Value::Datum(datum)]) => {
                self.close_net(datum)?;
                ready(done(Value::unit(), vec![]))
            }
            _ => Err(self.no_rule(Rule::PNet, "a network operation with the wrong arguments")),
        }
    }

    pub(super) fn finish_net(
        &mut self,
        op: Op,
        values: &[Value],
        reply: io::Result<Reply>,
    ) -> Outcome {
        let operation = match (op, values) {
            (Op::Connect, [Value::Capability(Sealed::Net(Capability::Host(host))), _]) => {
                format!("net.connect {}", host.name)
            }
            (
                Op::Listen,
                [
                    Value::Capability(Sealed::Net(Capability::Host(host))),
                    Value::Int(port),
                ],
            ) => format!("net.listen {}:{port}", host.name),
            (Op::Accept, _) => "net.accept".to_owned(),
            (Op::Read, _) => "net.read".to_owned(),
            (Op::Write, _) => "net.write".to_owned(),
            _ => return Outcome::Undefined("a network completion without a wait"),
        };
        let inout = if matches!(op, Op::Accept | Op::Read | Op::Write) {
            vec![values[0].clone()]
        } else {
            vec![]
        };
        let reply = match reply {
            Ok(Reply::AddressDenied {
                host,
                address,
                reason,
            }) => {
                return denied(
                    self.program,
                    &operation,
                    &address.to_string(),
                    &format!("{host}, which does not admit {reason}"),
                    inout,
                );
            }
            Ok(reply) => reply,
            Err(cause) => return io_error(self.program, &operation, &cause, inout),
        };
        let chain = match op {
            Op::Connect | Op::Listen => match &values[0] {
                Value::Capability(Sealed::Net(Capability::Host(grant))) => Rc::clone(&grant.chain),
                _ => return Outcome::Undefined("network wait without its host"),
            },
            Op::Accept => match listener(&values[0], self.program.net.listener) {
                Some((_, _, chain)) => Rc::clone(chain),
                None => return Outcome::Undefined("network accept without its listener"),
            },
            _ => Rc::default(),
        };
        let value = match (op, reply) {
            (Op::Connect | Op::Accept, Reply::Socket { handle, .. }) => {
                Value::Datum(Rc::new(Datum {
                    data: self.program.net.socket,
                    ctor: 0,
                    fields: vec![Value::Capability(Sealed::Net(Capability::Socket {
                        handle,
                        chain,
                    }))],
                    tag: Some(self.fresh_tag()),
                }))
            }
            (Op::Listen, Reply::Listening { handle, port }) => Value::Datum(Rc::new(Datum {
                data: self.program.net.listener,
                ctor: 0,
                fields: vec![Value::Capability(Sealed::Net(Capability::Listener {
                    handle,
                    port,
                    chain,
                }))],
                tag: Some(self.fresh_tag()),
            })),
            (Op::Read, Reply::Bytes(bytes)) => Value::Bytes(Rc::new(bytes)),
            (Op::Write, Reply::Count(count)) => Value::Int(count as i64),
            _ => return Outcome::Undefined("a network request answered with the wrong reply"),
        };
        result(self.program, value, inout)
    }

    pub(super) fn close_net(&mut self, datum: &Datum) -> Stepped {
        let Some(tag) = datum.tag else {
            return Err(self.no_rule(Rule::RClean, "a network resource without a live owner"));
        };
        let handle = match datum.fields.as_slice() {
            [Value::Capability(Sealed::Net(Capability::Socket { handle, .. }))]
                if datum.data == self.program.net.socket =>
            {
                *handle
            }
            [Value::Capability(Sealed::Net(Capability::Listener { handle, .. }))]
                if datum.data == self.program.net.listener =>
            {
                *handle
            }
            _ => return Err(self.no_rule(Rule::RClean, "a network resource without its handle")),
        };
        self.retire(tag)?;
        self.fire(Rule::PDriver);
        let _ = self.driver.network(NetRequest::Close { handle });
        Ok(())
    }
}
