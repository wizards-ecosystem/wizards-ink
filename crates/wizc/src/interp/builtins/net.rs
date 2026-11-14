use std::io;

use crate::authority::audit::{CapabilityEvent, EventKind};
use crate::authority::{Enforcer, net_target};
use crate::check::types::ModuleId;
use crate::check::world::{CapOp, HOST, LISTENER, NET_ERROR, SOCKET};
use crate::interp::value::{Heap, Value, WzBytes, WzList};
use crate::runtime::host::{HostOp, Reply};
use crate::runtime::network::{self, AddressDenied, GrantDenied, NetRequest};
use crate::span::Span;

use super::capabilities::{Denial, field, int, items, structure, text};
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

fn host_value(name: String, rights: i64, chain: Value, ports: Vec<i64>) -> Value {
    structure(
        HOST,
        vec![
            Value::str(name),
            Value::Int(rights),
            chain,
            Value::List(WzList::new(ports.into_iter().map(Value::Int).collect())),
        ],
    )
}

fn host_ports(host: &Value) -> Vec<i64> {
    items(field(host, 3)).iter().map(int).collect()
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

    /// Why a call on `host` is refused before the host is asked: revoked, missing the right, or off its ports.
    fn net_refusal(&mut self, host: &Value, needs: i64, port: i64) -> Option<GrantDenied> {
        let rights = int(field(host, 1));
        let chain = items(field(host, 2)).to_vec();
        if self.capability_state().revoked(&chain) {
            return Some(GrantDenied {
                required: rights_text(needs),
                granted: "nothing: it was revoked".to_string(),
            });
        }
        if rights & needs != needs {
            return Some(GrantDenied {
                required: rights_text(needs & !rights),
                granted: rights_text(rights),
            });
        }
        let ports = host_ports(host);
        (!ports.is_empty() && !ports.contains(&port)).then(|| GrantDenied {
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
                let reply = match self.driver().network(NetRequest::Shutdown { socket }) {
                    Ok(()) => self.ok_value(Value::unit()),
                    Err(error) => self.net_error(&error, "net.shutdown_write"),
                };
                Ok((reply, Some(args.swap_remove(0))))
            }
            CapOp::ListenerRelease | CapOp::SocketRelease => {
                let handle = int(field(&args[0], 0)) as u64;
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
        let granted: Vec<&str> = items(field(&args[0], 0)).iter().map(text).collect();
        let bounds: Vec<(&str, &str)> = items(field(&args[0], 1))
            .iter()
            .filter_map(|entry| {
                let Value::Tuple(pair) = entry else {
                    return None;
                };
                Some((text(&pair[0]), text(&pair[1])))
            })
            .collect();
        let (mut held, mut rights) = (0, 0);
        let mut ports: Option<Vec<i64>> = None;
        let mut limits = Vec::new();
        for right in [CONNECT, LISTEN] {
            let effect = right_effect(right);
            if !granted
                .iter()
                .any(|grant| *grant == effect || *grant == "net")
            {
                continue;
            }
            held |= right;
            let scoped: Vec<&str> = bounds
                .iter()
                .filter(|(bound, _)| *bound == effect || *bound == "net")
                .map(|(_, target)| *target)
                .collect();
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
                .collect();
            if matching.is_empty() {
                continue;
            }
            rights |= right;
            if !matching.contains(&None) {
                let listed: Vec<i64> = matching.into_iter().flatten().map(i64::from).collect();
                ports = Some(match ports {
                    None => listed,
                    Some(earlier) => earlier
                        .into_iter()
                        .filter(|port| listed.contains(port))
                        .collect(),
                });
            }
        }
        if rights == 0 || ports.as_ref().is_some_and(Vec::is_empty) {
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
        self.minted_from_root(
            "net.Host",
            &rights_text(rights),
            Some(name.clone()),
            "net.host",
        );
        self.ok_value(host_value(
            name,
            rights,
            Value::List(WzList::new(Vec::new())),
            ports.unwrap_or_default(),
        ))
    }

    fn narrow_host(&mut self, host: &Value, port: i64) -> Value {
        let name = text(field(host, 0)).to_string();
        if port_of(port).is_none() {
            return self.net_invalid(format!("{port} is not a port"));
        }
        if let Some(GrantDenied { required, granted }) = self.net_refusal(host, 0, port) {
            return self.net_denied(Denial {
                capability: "net.Host",
                operation: format!("net.host {name:?} port {port}"),
                required,
                granted,
                enforcer: Enforcer::HostEnforcement,
            });
        }
        self.audit(CapabilityEvent {
            kind: EventKind::Attenuated,
            effect: rights_text(int(field(host, 1))),
            capability: "net.Host",
            from: Some("net.Host"),
            target: Some(format!("{name}:{port}")),
            operation: "net.host".to_string(),
            enforcer: Enforcer::HostEnforcement,
        });
        self.ok_value(host_value(
            name,
            int(field(host, 1)),
            field(host, 2).clone(),
            vec![port],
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
                let (host, requested) = (field(&args[1], 0), int(field(&args[1], 1)));
                let rooted = items(field(&args[0], 0))
                    .iter()
                    .any(|grant| matches!(text(grant), "net" | "net.listen"));
                let refusal = if rooted {
                    self.net_refusal(host, LISTEN, requested)
                } else {
                    Some(GrantDenied {
                        required: rights_text(LISTEN),
                        granted: "nothing".to_string(),
                    })
                };
                if let Some(GrantDenied { required, granted }) = refusal {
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
            CapOp::NetAccept => Prepared::Submit(HostOp::Accept {
                listener: int(field(&args[0], 0)) as u64,
            }),
            CapOp::NetRead => {
                let Value::Int(max) = args[1] else {
                    unreachable!("a checked Int length")
                };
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
                let bind = &args[1];
                format!(
                    "net.listen {}:{}",
                    text(field(field(bind, 0), 0)),
                    int(field(bind, 1))
                )
            }
            CapOp::NetAccept => "net.accept".to_string(),
            CapOp::NetRead => "net.read".to_string(),
            _ => "net.write".to_string(),
        };
        let writeback = |args: &mut BuiltinArgs| {
            (!matches!(op, CapOp::NetConnect | CapOp::NetListen)).then(|| args.swap_remove(0))
        };
        match result {
            Err(error) => (self.net_error(&error, &what), writeback(args)),
            Ok(Reply::Socket { handle, .. }) => (
                self.ok_value(structure(SOCKET, vec![Value::Int(handle as i64)])),
                writeback(args),
            ),
            Ok(Reply::Listening { handle, port }) => (
                self.ok_value(structure(
                    LISTENER,
                    vec![Value::Int(handle as i64), Value::Int(i64::from(port))],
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
