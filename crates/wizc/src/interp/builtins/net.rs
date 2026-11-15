use std::io;

use crate::authority::audit::{CapabilityEvent, EventKind};
use crate::authority::{Enforcer, net_target};
use crate::check::types::ModuleId;
use crate::check::world::{CapOp, HOST, LISTENER, NET_ERROR, SOCKET};
use crate::interp::value::{Heap, Value, WzBytes, WzList};
use crate::runtime::host::{HostOp, Reply};
use crate::runtime::network::{self, AddressDenied, GrantDenied, NetRequest};
use crate::span::Span;

use super::capabilities::{
    Denial, covers, field, int, items, root_bounds, root_grants, structure, text,
};
use super::process::Prepared;
use super::{BuiltinArgs, Host, RawOutcome};

const INVALID: u32 = 0;
const NOT_FOUND: u32 = 1;
const REFUSED: u32 = 2;
const TIMED_OUT: u32 = 3;
const OTHER: u32 = 4;
const DENIED: u32 = 5;

const CONNECT: i64 = 1;
const LISTEN: i64 = 2;

fn rights_text(rights: i64) -> String {
    match (rights & CONNECT != 0, rights & LISTEN != 0) {
        (true, true) => "net.connect, net.listen",
        (true, false) => "net.connect",
        (false, true) => "net.listen",
        (false, false) => "nothing",
    }
    .to_string()
}

fn right_effect(right: i64) -> &'static str {
    if right == CONNECT {
        "net.connect"
    } else {
        "net.listen"
    }
}

fn port_of(value: i64) -> Option<u16> {
    u16::try_from(value).ok()
}

/// `connect` and `listen` are the ports each right admits; an empty list admits every port.
fn host_value(
    name: String,
    rights: i64,
    chain: Value,
    connect: Vec<i64>,
    listen: Vec<i64>,
) -> Value {
    let list =
        |ports: Vec<i64>| Value::List(WzList::new(ports.into_iter().map(Value::Int).collect()));
    structure(
        HOST,
        vec![
            Value::str(name),
            Value::Int(rights),
            chain,
            Value::Tuple(Heap::new(vec![list(connect), list(listen)])),
        ],
    )
}

fn host_ports(host: &Value, right: i64) -> Vec<i64> {
    let Value::Tuple(ports) = field(host, 3) else {
        unreachable!("a net.Host holds its ports by right")
    };
    items(&ports[usize::from(right == LISTEN)])
        .iter()
        .map(int)
        .collect()
}

fn admits(ports: &[i64], port: i64) -> bool {
    ports.is_empty() || ports.contains(&port)
}

impl dyn Host + '_ {
    fn net_denied(&mut self, denial: Denial) -> Value {
        self.denial_value(NET_ERROR, DENIED, denial)
    }

    fn net_error(&mut self, error: &io::Error, what: &str) -> Value {
        if let Some(denied) = AddressDenied::of(error) {
            return self.net_denied(Denial {
                capability: "net.Host",
                operation: what.to_string(),
                required: denied.address.to_string(),
                granted: format!("{}, which does not admit {}", denied.host, denied.reason),
                enforcer: Enforcer::HostEnforcement,
            });
        }
        if let Some(GrantDenied { required, granted }) = GrantDenied::of(error) {
            return self.net_denied(Denial {
                capability: "net.Host",
                operation: what.to_string(),
                required: required.clone(),
                granted: granted.clone(),
                enforcer: Enforcer::HostEnforcement,
            });
        }
        let (variant, detail) = match error.kind() {
            io::ErrorKind::NotFound => (NOT_FOUND, error.to_string()),
            io::ErrorKind::ConnectionRefused => (REFUSED, what.to_string()),
            io::ErrorKind::TimedOut => (TIMED_OUT, what.to_string()),
            io::ErrorKind::InvalidInput => (INVALID, error.to_string()),
            _ => (OTHER, format!("{what}: {error}")),
        };
        self.err_value(Value::Enum {
            id: NET_ERROR,
            variant,
            payload: Heap::new(vec![Value::str(detail)]),
        })
    }

    fn net_invalid(&self, detail: String) -> Value {
        self.err_value(Value::Enum {
            id: NET_ERROR,
            variant: INVALID,
            payload: Heap::new(vec![Value::str(detail)]),
        })
    }

    fn net_revoked(&mut self, chain: &Value, required: String) -> Option<GrantDenied> {
        let chain = items(chain).to_vec();
        self.capability_state()
            .revoked(&chain)
            .then(|| GrantDenied {
                required,
                granted: "nothing: it was revoked".to_string(),
            })
    }

    /// Why a call on `host` is refused before the host is asked: revoked, missing the right, or off its ports.
    fn net_refusal(&mut self, host: &Value, needs: i64, port: i64) -> Option<GrantDenied> {
        let rights = int(field(host, 1));
        if let Some(revoked) = self.net_revoked(field(host, 2), rights_text(needs)) {
            return Some(revoked);
        }
        if rights & needs != needs {
            return Some(GrantDenied {
                required: rights_text(needs & !rights),
                granted: rights_text(rights),
            });
        }
        let ports = host_ports(host, needs);
        (!admits(&ports, port)).then(|| GrantDenied {
            required: format!("port {port}"),
            granted: format!("ports {ports:?}"),
        })
    }

    pub(super) fn net_builtin(
        &mut self,
        op: CapOp,
        args: &mut BuiltinArgs,
        module: ModuleId,
        span: Span,
    ) -> RawOutcome {
        let plain = |value: Value| Ok((value, None));
        match op {
            CapOp::NetHost => plain(self.net_host(args)),
            CapOp::NetName => plain(field(&args[0], 0).clone()),
            CapOp::NetLocalPort => plain(field(&args[0], 1).clone()),
            CapOp::NetShutdown => {
                let socket = int(field(&args[0], 0)) as u64;
                let reply = if let Some(GrantDenied { required, granted }) =
                    self.net_revoked(field(&args[0], 1), "net.shutdown_write".to_string())
                {
                    self.net_error(&GrantDenied::error(required, granted), "net.shutdown_write")
                } else {
                    match self.driver().network(NetRequest::Shutdown { socket }) {
                        Ok(()) => self.ok_value(Value::unit()),
                        Err(error) => self.net_error(&error, "net.shutdown_write"),
                    }
                };
                Ok((reply, Some(args.swap_remove(0))))
            }
            CapOp::ListenerRelease | CapOp::SocketRelease => {
                let handle = int(field(&args[0], 0)) as u64;
                args.swap_remove(0);
                let _ = self.driver().network(NetRequest::Close { handle });
                plain(Value::unit())
            }
            CapOp::NetConnect
            | CapOp::NetListen
            | CapOp::NetAccept
            | CapOp::NetRead
            | CapOp::NetWrite => Err(self.panic_at(module, span, crate::interp::VM_ONLY)),
            _ => unreachable!("a network operation"),
        }
    }

    fn net_host(&mut self, args: &BuiltinArgs) -> Value {
        let Value::Struct { id, .. } = &args[0] else {
            unreachable!("a checked capability argument")
        };
        if *id == HOST {
            return self.narrow_host(&args[0], args.int(1));
        }
        let name = network::canonical_host(args.text(1));
        if !network::valid_host(&name) {
            return self.net_invalid(format!("{name:?} is not a host name"));
        }
        let granted: Vec<&str> = root_grants(&args[0]).collect();
        let (mut held, mut rights) = (0, 0);
        let mut ports = [Vec::new(), Vec::new()];
        let mut limits = Vec::new();
        for (at, right) in [CONNECT, LISTEN].into_iter().enumerate() {
            let effect = right_effect(right);
            if !granted.iter().any(|grant| covers(grant, effect)) {
                continue;
            }
            held |= right;
            let scoped: Vec<&str> = root_bounds(&args[0], effect).collect();
            if scoped.is_empty() {
                rights |= right;
                continue;
            }
            limits.extend(scoped.iter().map(|target| format!("{effect}:{target}")));
            let matching: Vec<Option<u16>> = scoped
                .iter()
                .filter_map(|target| net_target(target))
                .filter(|(host, _)| *host == name)
                .map(|(_, port)| port)
                .filter(|port| right == CONNECT || port.is_some())
                .collect();
            if matching.is_empty() {
                continue;
            }
            rights |= right;
            if !matching.contains(&None) {
                ports[at] = matching.into_iter().flatten().map(i64::from).collect();
            }
        }
        if rights == 0 {
            return self.net_denied(Denial {
                capability: "net.Host",
                operation: format!("net.host {name:?}"),
                required: format!("net:{name}"),
                granted: if limits.is_empty() {
                    rights_text(held)
                } else {
                    limits.join(", ")
                },
                enforcer: Enforcer::HostEnforcement,
            });
        }
        self.narrowed_from_root(
            "net.Host",
            &rights_text(rights),
            Some(name.clone()),
            "net.host",
        );
        let [connect, listen] = ports;
        self.ok_value(host_value(
            name,
            rights,
            Value::List(WzList::new(Vec::new())),
            connect,
            listen,
        ))
    }

    fn narrow_host(&mut self, host: &Value, port: i64) -> Value {
        let name = text(field(host, 0)).to_string();
        if port_of(port).is_none() {
            return self.net_invalid(format!("{port} is not a port"));
        }
        let held = int(field(host, 1));
        let chain = items(field(host, 2)).to_vec();
        let admitted: Vec<i64> = [CONNECT, LISTEN]
            .into_iter()
            .filter(|right| held & right != 0 && admits(&host_ports(host, *right), port))
            .collect();
        let refusal = if self.capability_state().revoked(&chain) {
            Some((rights_text(0), "nothing: it was revoked".to_string()))
        } else if admitted.is_empty() {
            let mut ports: Vec<i64> = [CONNECT, LISTEN]
                .into_iter()
                .filter(|right| held & right != 0)
                .flat_map(|right| host_ports(host, right))
                .collect();
            ports.sort_unstable();
            ports.dedup();
            Some((format!("port {port}"), format!("ports {ports:?}")))
        } else {
            None
        };
        if let Some((required, granted)) = refusal {
            return self.net_denied(Denial {
                capability: "net.Host",
                operation: format!("net.host {name:?} port {port}"),
                required,
                granted,
                enforcer: Enforcer::HostEnforcement,
            });
        }
        let rights: i64 = admitted.iter().fold(0, |rights, right| rights | *right);
        self.audit(CapabilityEvent {
            kind: EventKind::Attenuated,
            effect: rights_text(rights),
            capability: "net.Host",
            from: Some("net.Host"),
            target: Some(format!("{name}:{port}")),
            operation: "net.host".to_string(),
            enforcer: Enforcer::HostEnforcement,
            boundary: None,
        });
        let narrowed = |right: i64| {
            if rights & right == 0 {
                Vec::new()
            } else {
                vec![port]
            }
        };
        self.ok_value(host_value(
            name,
            rights,
            field(host, 2).clone(),
            narrowed(CONNECT),
            narrowed(LISTEN),
        ))
    }

    pub(super) fn begin_net(
        &mut self,
        op: CapOp,
        args: &[Value],
        module: ModuleId,
        span: Span,
    ) -> Result<Prepared, Box<crate::interp::Panic>> {
        Ok(match op {
            CapOp::NetConnect => {
                let host = &args[0];
                let Value::Int(requested) = args[1] else {
                    unreachable!("a checked Int port")
                };
                if let Some(GrantDenied { required, granted }) =
                    self.net_refusal(host, CONNECT, requested)
                {
                    return Ok(Prepared::Done(Err(GrantDenied::error(required, granted))));
                }
                match port_of(requested).filter(|port| *port != 0) {
                    Some(port) => Prepared::Submit(HostOp::Connect {
                        host: text(field(host, 0)).to_string(),
                        port,
                    }),
                    None => Prepared::Done(Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        format!("{requested} is not a port to connect to"),
                    ))),
                }
            }
            CapOp::NetListen => {
                let host = &args[0];
                let Value::Int(requested) = args[1] else {
                    unreachable!("a checked Int port")
                };
                if let Some(GrantDenied { required, granted }) =
                    self.net_refusal(host, LISTEN, requested)
                {
                    return Ok(Prepared::Done(Err(GrantDenied::error(required, granted))));
                }
                match port_of(requested) {
                    Some(port) => Prepared::Submit(HostOp::Listen {
                        host: text(field(host, 0)).to_string(),
                        port,
                    }),
                    None => Prepared::Done(Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        format!("{requested} is not a port"),
                    ))),
                }
            }
            CapOp::NetAccept => {
                if let Some(GrantDenied { required, granted }) =
                    self.net_revoked(field(&args[0], 2), "net.accept".to_string())
                {
                    return Ok(Prepared::Done(Err(GrantDenied::error(required, granted))));
                }
                Prepared::Submit(HostOp::Accept {
                    listener: int(field(&args[0], 0)) as u64,
                })
            }
            CapOp::NetRead => {
                let Value::Int(max) = args[1] else {
                    unreachable!("a checked Int length")
                };
                if let Some(GrantDenied { required, granted }) =
                    self.net_revoked(field(&args[0], 1), "net.read".to_string())
                {
                    return Ok(Prepared::Done(Err(GrantDenied::error(required, granted))));
                }
                if max < 1 {
                    return Err(self.panic_at(module, span, "net.read needs max >= 1"));
                }
                Prepared::Submit(HostOp::Recv {
                    socket: int(field(&args[0], 0)) as u64,
                    max: max as u64,
                })
            }
            CapOp::NetWrite => {
                let Value::Bytes(bytes) = &args[1] else {
                    unreachable!("a checked Bytes argument")
                };
                if let Some(GrantDenied { required, granted }) =
                    self.net_revoked(field(&args[0], 1), "net.write".to_string())
                {
                    return Ok(Prepared::Done(Err(GrantDenied::error(required, granted))));
                }
                if bytes.as_slice().is_empty() {
                    return Ok(Prepared::Done(Ok(Reply::Count(0))));
                }
                Prepared::Submit(HostOp::Send {
                    socket: int(field(&args[0], 0)) as u64,
                    bytes: bytes.as_slice().to_vec(),
                })
            }
            _ => unreachable!("a parking network operation"),
        })
    }

    pub(super) fn ended_net(
        &mut self,
        op: CapOp,
        args: &mut BuiltinArgs,
        result: io::Result<Reply>,
    ) -> (Value, Option<Value>) {
        let what = match op {
            CapOp::NetConnect => format!("net.connect {}", text(field(&args[0], 0))),
            CapOp::NetListen => {
                format!("net.listen {}:{}", text(field(&args[0], 0)), int(&args[1]))
            }
            CapOp::NetAccept => "net.accept".to_string(),
            CapOp::NetRead => "net.read".to_string(),
            _ => "net.write".to_string(),
        };
        let chain = match op {
            CapOp::NetConnect | CapOp::NetListen | CapOp::NetAccept => field(&args[0], 2).clone(),
            _ => Value::List(WzList::new(Vec::new())),
        };
        let writeback = |args: &mut BuiltinArgs| {
            (!matches!(op, CapOp::NetConnect | CapOp::NetListen)).then(|| args.swap_remove(0))
        };
        match result {
            Err(error) => (self.net_error(&error, &what), writeback(args)),
            Ok(Reply::Socket { handle, .. }) => (
                self.ok_value(structure(SOCKET, vec![Value::Int(handle as i64), chain])),
                writeback(args),
            ),
            Ok(Reply::Listening { handle, port }) => (
                self.ok_value(structure(
                    LISTENER,
                    vec![
                        Value::Int(handle as i64),
                        Value::Int(i64::from(port)),
                        chain,
                    ],
                )),
                writeback(args),
            ),
            Ok(Reply::Bytes(bytes)) => (
                self.ok_value(Value::Bytes(WzBytes::new(bytes))),
                writeback(args),
            ),
            Ok(Reply::Count(count)) => (self.ok_value(Value::Int(count as i64)), writeback(args)),
            Ok(reply) => unreachable!("{op:?} cannot complete with {reply:?}"),
        }
    }
}
