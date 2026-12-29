use std::fmt;
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use super::MAX_DELAY_MS;
use super::files::Handle;

#[derive(Clone, PartialEq, Eq, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[cfg_attr(feature = "serde", serde(tag = "op", rename_all = "camelCase"))]
pub enum NetRequest {
    Shutdown { socket: Handle },
    Close { handle: Handle },
}

impl NetRequest {
    pub fn operation(&self) -> String {
        match self {
            Self::Shutdown { socket } => format!("net.shutdown_write:#{socket}"),
            Self::Close { handle } => format!("net.close:#{handle}"),
        }
    }
}

pub type NetOutcome = io::Result<()>;

pub fn render_net(outcome: &NetOutcome) -> String {
    match outcome {
        Ok(()) => "Ok".to_string(),
        Err(error) => format!("Err({:?})", error.kind()),
    }
}

/// A host name or address spelled one way: addresses in their canonical text, names in lower case.
pub fn canonical_host(host: &str) -> String {
    literal(host).map_or_else(|| host.to_ascii_lowercase(), |address| address.to_string())
}

/// Whether `name` may name a host: an address, or letters, digits, dots, hyphens and underscores.
pub fn valid_host(name: &str) -> bool {
    literal(name).is_some()
        || (!name.is_empty()
            && name.len() <= 253
            && name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '.' | '_')))
}

/// An address the grant does not admit, carried inside a `PermissionDenied` error so the guest sees which one.
#[derive(Debug)]
pub struct AddressDenied {
    pub host: String,
    pub address: IpAddr,
    pub reason: &'static str,
}

impl fmt::Display for AddressDenied {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "{} is {}, which {} does not admit",
            self.address, self.reason, self.host
        )
    }
}

impl std::error::Error for AddressDenied {}

impl AddressDenied {
    pub fn of(error: &io::Error) -> Option<&Self> {
        error.get_ref()?.downcast_ref()
    }
}

/// A call the capability's own rights or ports refuse, before any host operation.
#[derive(Debug)]
pub struct GrantDenied {
    pub required: String,
    pub granted: String,
}

impl fmt::Display for GrantDenied {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "needs {}, and the capability holds {}",
            self.required, self.granted
        )
    }
}

impl std::error::Error for GrantDenied {}

impl GrantDenied {
    pub fn error(required: String, granted: String) -> io::Error {
        io::Error::new(io::ErrorKind::PermissionDenied, Self { required, granted })
    }

    pub fn of(error: &io::Error) -> Option<&Self> {
        error.get_ref()?.downcast_ref()
    }
}

/// The address a host spelled as a literal, an IPv6 one optionally in one pair of brackets; a name is `None`.
pub fn literal(host: &str) -> Option<IpAddr> {
    match host
        .strip_prefix('[')
        .and_then(|rest| rest.strip_suffix(']'))
    {
        Some(inner) => inner.parse::<Ipv6Addr>().ok().map(IpAddr::V6),
        None => host.parse().ok(),
    }
}

/// Admits a resolved or connected address for the host and its private name grant.
pub fn admit(host: &str, address: IpAddr, private: bool) -> io::Result<()> {
    let denied = |reason| {
        io::Error::new(
            io::ErrorKind::PermissionDenied,
            AddressDenied {
                host: host.to_string(),
                address,
                reason,
            },
        )
    };
    match literal(host) {
        Some(named) if named == address => Ok(()),
        Some(_) => Err(denied("any other address")),
        None if private && private_address(address) => Ok(()),
        None => internal(address).map_or(Ok(()), |class| Err(denied(class))),
    }
}

fn private_address(address: IpAddr) -> bool {
    let private_v4 = |address: Ipv4Addr| address.is_loopback() || address.is_private();
    match address {
        IpAddr::V4(address) => private_v4(address),
        IpAddr::V6(address) => {
            let first = address.segments()[0];
            if address.segments()[..3] == [0x64, 0xff9b, 1] {
                return false;
            }
            embedded_v4(address).map_or_else(
                || address.is_loopback() || address.is_unique_local() || first & 0xffc0 == 0xfec0,
                private_v4,
            )
        }
    }
}

fn internal(address: IpAddr) -> Option<&'static str> {
    match address {
        IpAddr::V4(address) => internal_v4(address),
        IpAddr::V6(address) => {
            embedded_v4(address).map_or_else(|| internal_v6(address), internal_v4)
        }
    }
}

/// The IPv4 address an IPv6 one carries: mapped, translated (`::ffff:0:0/96`), compatible, NAT64 (`64:ff9b::/96`) or 6to4 (`2002::/16`).
fn embedded_v4(address: Ipv6Addr) -> Option<Ipv4Addr> {
    let joined = |high: u16, low: u16| Ipv4Addr::from((u32::from(high) << 16) | u32::from(low));
    match address.segments() {
        [0, 0, 0, 0, 0, 0xffff, high, low]
        | [0, 0, 0, 0, 0xffff, 0, high, low]
        | [0x64, 0xff9b, 0, 0, 0, 0, high, low]
        | [0x2002, high, low, ..] => Some(joined(high, low)),
        [0, 0, 0, 0, 0, 0, high, low] if high != 0 || low > 1 => Some(joined(high, low)),
        _ => None,
    }
}

fn internal_v4(address: Ipv4Addr) -> Option<&'static str> {
    let [first, second, ..] = address.octets();
    Some(if address.is_loopback() {
        "a loopback address"
    } else if address.is_private() {
        "a private address"
    } else if address.is_link_local() {
        "a link-local address"
    } else if address.is_unspecified() {
        "an unspecified address"
    } else if first == 0 {
        "a this-network address"
    } else if address.is_broadcast() || address.is_multicast() || first >= 240 {
        "a broadcast, multicast or reserved address"
    } else if first == 100 && (64..128).contains(&second) {
        "a shared carrier-grade address"
    } else {
        return None;
    })
}

fn internal_v6(address: Ipv6Addr) -> Option<&'static str> {
    let first = address.segments()[0];
    Some(if address.is_loopback() {
        "a loopback address"
    } else if address.is_unspecified() {
        "an unspecified address"
    } else if first & 0xffc0 == 0xfe80 {
        "a link-local address"
    } else if first & 0xfe00 == 0xfc00 || first & 0xffc0 == 0xfec0 {
        "a private address"
    } else if address.segments()[..3] == [0x64, 0xff9b, 1] {
        "a local-use NAT64 address, which may translate to any private one"
    } else if address.is_multicast() {
        "a multicast address"
    } else {
        return None;
    })
}

#[derive(Clone, PartialEq, Eq, Default, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(
    feature = "serde",
    serde(default, deny_unknown_fields, rename_all = "camelCase")
)]
pub struct ScriptedNetwork {
    pub names: Vec<ScriptedName>,
    pub servers: Vec<ScriptedServer>,
    pub clients: Vec<ScriptedClient>,
}

/// What resolving a name answers, `delay_ms` late: the nth resolution gets the nth list, and the last list answers every later one.
#[derive(Clone, PartialEq, Eq, Default, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(
    feature = "serde",
    serde(default, deny_unknown_fields, rename_all = "camelCase")
)]
pub struct ScriptedName {
    pub name: String,
    pub answers: Vec<Vec<String>>,
    pub delay_ms: u64,
}

/// What a connection to `address:port` finds: it is refused, or it sends `response` in chunks, each `delay_ms` late.
/// The nth connection to an endpoint meets the nth entry for it, and the last entry meets every later one.
#[derive(Clone, PartialEq, Eq, Default, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(
    feature = "serde",
    serde(default, deny_unknown_fields, rename_all = "camelCase")
)]
pub struct ScriptedServer {
    pub address: String,
    pub port: u16,
    pub refuse: bool,
    pub response: Vec<String>,
    pub delay_ms: u64,
}

/// A connection that arrives at the listener on `port` and sends `request`; `port` 0 meets any listener.
#[derive(Clone, PartialEq, Eq, Default, Debug)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(
    feature = "serde",
    serde(default, deny_unknown_fields, rename_all = "camelCase")
)]
pub struct ScriptedClient {
    pub port: u16,
    pub request: Vec<String>,
    pub delay_ms: u64,
}

impl ScriptedNetwork {
    pub fn validate(&self) -> Result<(), String> {
        for entry in &self.names {
            if entry.name.is_empty() || literal(&entry.name).is_some() {
                return Err("a scripted name needs a host name, not an address".to_string());
            }
            if entry.answers.is_empty() {
                return Err(format!("scripted name `{}` has no answers", entry.name));
            }
            check_chunks(&[], entry.delay_ms, &entry.name)?;
            for address in entry.answers.iter().flatten() {
                if address.parse::<IpAddr>().is_err() {
                    return Err(format!(
                        "scripted name `{}` answers `{address}`, which is not an address",
                        entry.name
                    ));
                }
            }
        }
        for server in &self.servers {
            if server.address.parse::<IpAddr>().is_err() {
                return Err(format!(
                    "scripted server `{}` needs an address",
                    server.address
                ));
            }
            if server.port == 0 {
                return Err(format!("scripted server `{}` needs a port", server.address));
            }
            check_chunks(&server.response, server.delay_ms, &server.address)?;
        }
        for client in &self.clients {
            check_chunks(&client.request, client.delay_ms, "a scripted client")?;
        }
        Ok(())
    }
}

fn check_chunks(chunks: &[String], delay_ms: u64, owner: &str) -> Result<(), String> {
    if chunks.iter().any(String::is_empty) {
        return Err(format!(
            "{owner} has an empty chunk, which would read as end of file"
        ));
    }
    if delay_ms > MAX_DELAY_MS {
        return Err(format!(
            "{owner} needs a delay of at most {MAX_DELAY_MS} ms"
        ));
    }
    Ok(())
}
