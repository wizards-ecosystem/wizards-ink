use std::collections::{BTreeMap, VecDeque};
use std::io;
use std::net::{IpAddr, SocketAddr};

use super::files::Handle;
use super::host::{HostOp, OpId, Reply};
use super::network::{self, NetOutcome, NetRequest};
use super::{Fault, SimulationDriver, gone};

const FIRST_PORT: u16 = 40_000;

/// One end of a connection. A scripted peer's bytes are all queued when it opens and its writes are discarded;
/// a program's own connection has `peer`, the other end, which its writes reach in order.
#[derive(Debug)]
struct Stream {
    incoming: VecDeque<Vec<u8>>,
    delay_ms: u64,
    peer: Option<Handle>,
    /// The local port a connector's end holds until it closes.
    local: Option<u16>,
    /// No more bytes will arrive: the peer shut its writes down or closed.
    ended: bool,
    shut: bool,
}

#[derive(Debug)]
struct Listener {
    address: IpAddr,
    port: u16,
    /// Connections the program made to this listener that no accept has taken yet, with the connector's address.
    backlog: VecDeque<(Handle, String)>,
}

/// What the world's network has done so far: how often each name resolved and each endpoint was reached.
#[derive(Debug, Default)]
pub(super) struct State {
    resolutions: BTreeMap<String, usize>,
    reached: BTreeMap<(IpAddr, u16), usize>,
    taken: Vec<bool>,
    next_port: u16,
    listeners: BTreeMap<Handle, Listener>,
    streams: BTreeMap<Handle, Stream>,
}

impl State {
    #[cfg(not(target_family = "wasm"))]
    pub(super) fn is_pristine(&self) -> bool {
        self.resolutions.is_empty()
            && self.reached.is_empty()
            && self.taken.is_empty()
            && self.next_port == 0
            && self.listeners.is_empty()
            && self.streams.is_empty()
    }
}

/// Whether a listener bound at `bound` hears a connection to `address`: the same address, or a loopback one when it is bound to its family's unspecified address.
fn hears(bound: IpAddr, address: IpAddr) -> bool {
    let any = bound.is_unspecified() && bound.is_ipv4() == address.is_ipv4();
    bound == address || (any && address.is_loopback())
}

fn broken(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::BrokenPipe, message.to_string())
}

impl SimulationDriver {
    /// How long a submitted network operation takes, and the scripted client an accept will meet.
    pub(super) fn net_timing(&mut self, op: &HostOp) -> (u64, Option<usize>) {
        match op {
            HostOp::Accept { listener } => {
                let Some(bound) = self.simulated_net.listeners.get(listener) else {
                    return (0, None);
                };
                if !bound.backlog.is_empty() {
                    return (0, None);
                }
                let found = self.next_client(bound.port);
                if let Some(index) = found {
                    self.simulated_net
                        .taken
                        .resize(self.network.clients.len(), false);
                    self.simulated_net.taken[index] = true;
                }
                (
                    found.map_or(0, |index| self.network.clients[index].delay_ms),
                    found,
                )
            }
            HostOp::Recv { socket, .. } | HostOp::Send { socket, .. } => (
                self.simulated_net
                    .streams
                    .get(socket)
                    .map_or(0, |stream| stream.delay_ms),
                None,
            ),
            HostOp::Connect { host, .. } | HostOp::Listen { host, .. } => (
                self.network
                    .names
                    .iter()
                    .find(|entry| entry.name == *host)
                    .map_or(0, |entry| entry.delay_ms),
                None,
            ),
            _ => (0, None),
        }
    }

    /// Whether the operation waits for the program's own peer: an accept with no connection to take, or a read with
    /// nothing to read before the end. A scripted failure is the host's answer and waits for nothing.
    pub(super) fn net_waits(&self, op: &HostOp, claim: Option<usize>, fault: &Fault) -> bool {
        if matches!(fault, Fault::Error(_)) {
            return false;
        }
        match op {
            HostOp::Accept { listener } => {
                claim.is_none()
                    && self
                        .simulated_net
                        .listeners
                        .get(listener)
                        .is_none_or(|bound| bound.backlog.is_empty())
            }
            HostOp::Recv { socket, .. } => self
                .simulated_net
                .streams
                .get(socket)
                .is_some_and(|stream| stream.incoming.is_empty() && !stream.ended),
            _ => false,
        }
    }

    /// Whether the operation is an accept whose listener holds a connection of the program's own.
    pub(super) fn backlogged(&self, op: &HostOp) -> bool {
        let HostOp::Accept { listener } = op else {
            return false;
        };
        self.simulated_net
            .listeners
            .get(listener)
            .is_some_and(|bound| !bound.backlog.is_empty())
    }

    /// Gives a scripted client an accept claimed back to the listeners, when that accept answers no connection with it.
    pub(super) fn release_client(&mut self, claim: Option<usize>) {
        if let Some(index) = claim {
            self.simulated_net.taken[index] = false;
        }
    }

    fn next_client(&self, port: u16) -> Option<usize> {
        self.network
            .clients
            .iter()
            .enumerate()
            .position(|(index, client)| {
                (client.port == 0 || client.port == port)
                    && !self
                        .simulated_net
                        .taken
                        .get(index)
                        .copied()
                        .unwrap_or(false)
            })
    }

    fn resolve_host(&mut self, host: &str) -> io::Result<Vec<IpAddr>> {
        if let Some(address) = network::literal(host) {
            return Ok(vec![address]);
        }
        let entry = self
            .network
            .names
            .iter()
            .find(|entry| entry.name == host)
            .ok_or_else(|| {
                io::Error::new(io::ErrorKind::NotFound, format!("{host}: no such name"))
            })?;
        let count = self
            .simulated_net
            .resolutions
            .entry(host.to_string())
            .or_default();
        let answer = &entry.answers[(*count).min(entry.answers.len() - 1)];
        *count += 1;
        Ok(answer
            .iter()
            .map(|address| address.parse().expect("a validated address"))
            .collect())
    }

    fn open_stream(&mut self, chunks: &[String], delay_ms: u64) -> Handle {
        let handle = self.sim_handle();
        let stream = Stream {
            incoming: chunks
                .iter()
                .map(|chunk| chunk.as_bytes().to_vec())
                .collect(),
            delay_ms,
            peer: None,
            local: None,
            ended: true,
            shut: false,
        };
        self.simulated_net.streams.insert(handle, stream);
        handle
    }

    fn port_held(&self, port: u16) -> bool {
        self.simulated_net
            .listeners
            .values()
            .any(|bound| bound.port == port)
            || self
                .simulated_net
                .streams
                .values()
                .any(|stream| stream.local == Some(port))
            || self
                .network
                .servers
                .iter()
                .any(|server| server.port == port)
    }

    /// The next port from `FIRST_PORT` up, in turn, that no listener or open connection holds and the world scripts
    /// no server on; `None` once every one is held.
    fn free_port(&mut self) -> Option<u16> {
        let start = self.simulated_net.next_port.max(FIRST_PORT);
        let port = (start..=u16::MAX)
            .chain(FIRST_PORT..start)
            .find(|port| !self.port_held(*port))?;
        self.simulated_net.next_port = port.checked_add(1).unwrap_or(FIRST_PORT);
        Some(port)
    }

    /// Both ends of a connection to the program's own listener: the connector's is answered, the other waits in
    /// the listener's backlog for an accept.
    fn connect_to_listener(
        &mut self,
        listener: Handle,
        address: IpAddr,
        port: u16,
    ) -> io::Result<Reply> {
        let local = self.free_port().ok_or_else(|| {
            io::Error::new(io::ErrorKind::AddrNotAvailable, "no local port is free")
        })?;
        let near = self.sim_handle();
        let far = self.sim_handle();
        for (end, peer, held) in [(near, far, Some(local)), (far, near, None)] {
            self.simulated_net.streams.insert(
                end,
                Stream {
                    incoming: VecDeque::new(),
                    delay_ms: 0,
                    peer: Some(peer),
                    local: held,
                    ended: false,
                    shut: false,
                },
            );
        }
        let from = SocketAddr::new(address, local).to_string();
        if let Some(bound) = self.simulated_net.listeners.get_mut(&listener) {
            bound.backlog.push_back((far, from));
        }
        self.wake_parked();
        Ok(Reply::Socket {
            handle: near,
            peer: SocketAddr::new(address, port).to_string(),
        })
    }

    fn net_connect(&mut self, host: &str, port: u16, private: bool) -> io::Result<Reply> {
        let candidates = self.resolve_host(host)?;
        for address in &candidates {
            network::admit(host, *address, private)?;
        }
        for address in candidates {
            let own = self
                .simulated_net
                .listeners
                .iter()
                .find(|(_, bound)| bound.port == port && hears(bound.address, address))
                .map(|(handle, _)| *handle);
            if let Some(listener) = own {
                network::admit(host, address, private)?;
                return self.connect_to_listener(listener, address, port);
            }
            let reached = self
                .simulated_net
                .reached
                .entry((address, port))
                .or_default();
            let nth = *reached;
            *reached += 1;
            let entries: Vec<usize> = self
                .network
                .servers
                .iter()
                .enumerate()
                .filter(|(_, server)| server.port == port && server.address.parse() == Ok(address))
                .map(|(index, _)| index)
                .collect();
            let Some(&index) = entries.get(nth.min(entries.len().saturating_sub(1))) else {
                continue;
            };
            let server = self.network.servers[index].clone();
            if server.refuse {
                continue;
            }
            network::admit(host, address, private)?;
            let peer = format!("{address}:{port}");
            let handle = self.open_stream(&server.response, server.delay_ms);
            return Ok(Reply::Socket { handle, peer });
        }
        Err(io::Error::new(
            io::ErrorKind::ConnectionRefused,
            format!("{host}:{port}: connection refused"),
        ))
    }

    fn net_listen(&mut self, host: &str, port: u16) -> io::Result<Reply> {
        let address = *self.resolve_host(host)?.first().ok_or_else(|| {
            io::Error::new(io::ErrorKind::NotFound, format!("{host}: no address"))
        })?;
        network::admit(host, address, false)?;
        let port = match port {
            0 => self.free_port().ok_or_else(|| {
                io::Error::new(io::ErrorKind::AddrInUse, "no port is free to listen on")
            })?,
            port => port,
        };
        if self
            .simulated_net
            .listeners
            .values()
            .any(|bound| bound.port == port)
        {
            return Err(io::Error::new(
                io::ErrorKind::AddrInUse,
                format!("port {port} is in use"),
            ));
        }
        if let Some(server) = self.network.servers.iter().find(|server| {
            server.port == port
                && server
                    .address
                    .parse()
                    .is_ok_and(|scripted| hears(address, scripted))
        }) {
            return Err(io::Error::new(
                io::ErrorKind::AddrInUse,
                format!("{}:{port} is a server the world scripts", server.address),
            ));
        }
        let handle = self.sim_handle();
        self.simulated_net.listeners.insert(
            handle,
            Listener {
                address,
                port,
                backlog: VecDeque::new(),
            },
        );
        Ok(Reply::Listening { handle, port })
    }

    pub(super) fn net_finish(
        &mut self,
        op: HostOp,
        claim: Option<usize>,
        fault: &Fault,
    ) -> io::Result<Reply> {
        let limit = match fault {
            Fault::Short(limit) => (*limit).max(1),
            _ => u64::MAX,
        };
        match op {
            HostOp::Connect {
                host,
                port,
                private,
            } => self.net_connect(&host, port, private),
            HostOp::Listen { host, port } => self.net_listen(&host, port),
            HostOp::Accept { listener } => {
                let bound = self
                    .simulated_net
                    .listeners
                    .get_mut(&listener)
                    .ok_or_else(|| gone(listener))?;
                if let Some((handle, peer)) = bound.backlog.pop_front() {
                    self.release_client(claim);
                    return Ok(Reply::Socket { handle, peer });
                }
                let index = claim.ok_or_else(|| gone(listener))?;
                let client = self.network.clients[index].clone();
                let peer = format!("client-{index}");
                let handle = self.open_stream(&client.request, client.delay_ms);
                Ok(Reply::Socket { handle, peer })
            }
            HostOp::Recv { socket, max } => {
                let stream = self
                    .simulated_net
                    .streams
                    .get_mut(&socket)
                    .ok_or_else(|| gone(socket))?;
                let Some(mut chunk) = stream.incoming.pop_front() else {
                    return Ok(Reply::Bytes(Vec::new()));
                };
                let take = usize::try_from(max.min(limit)).unwrap_or(usize::MAX);
                if chunk.len() > take {
                    stream.incoming.push_front(chunk.split_off(take));
                }
                Ok(Reply::Bytes(chunk))
            }
            HostOp::Send { socket, mut bytes } => {
                let stream = self
                    .simulated_net
                    .streams
                    .get(&socket)
                    .ok_or_else(|| gone(socket))?;
                bytes.truncate(usize::try_from(limit).unwrap_or(usize::MAX));
                let accepted = bytes.len() as u64;
                let Some(peer) = stream.peer else {
                    return Ok(Reply::Count(accepted));
                };
                if stream.shut {
                    return Err(broken("the socket's writes are shut down"));
                }
                let far = self
                    .simulated_net
                    .streams
                    .get_mut(&peer)
                    .ok_or_else(|| broken("the peer closed the connection"))?;
                far.incoming.push_back(bytes);
                self.wake_parked();
                Ok(Reply::Count(accepted))
            }
            _ => unreachable!("only network operations reach the network"),
        }
    }

    /// Closes one end of a program's own connection: the other end reads to the end of what was sent, and its writes fail.
    fn drop_stream(&mut self, handle: Handle) {
        if let Some(Stream {
            peer: Some(peer), ..
        }) = self.simulated_net.streams.remove(&handle)
            && let Some(far) = self.simulated_net.streams.get_mut(&peer)
        {
            far.ended = true;
        }
    }

    pub(super) fn sim_network(&mut self, request: &NetRequest) -> NetOutcome {
        match request {
            NetRequest::Shutdown { socket } => {
                let stream = self
                    .simulated_net
                    .streams
                    .get_mut(socket)
                    .ok_or_else(|| gone(*socket))?;
                if let Some(peer) = stream.peer {
                    stream.shut = true;
                    if let Some(far) = self.simulated_net.streams.get_mut(&peer) {
                        far.ended = true;
                    }
                    self.wake_parked();
                }
                Ok(())
            }
            NetRequest::Close { handle } => {
                self.drop_stream(*handle);
                if let Some(bound) = self.simulated_net.listeners.remove(handle) {
                    for (pending, _) in bound.backlog {
                        self.drop_stream(pending);
                    }
                }
                let discarded: Vec<OpId> = self
                    .scripted
                    .outstanding
                    .iter()
                    .filter(|(_, outstanding)| {
                        matches!(
                            &outstanding.op,
                            HostOp::Accept { listener: target }
                                | HostOp::Recv { socket: target, .. }
                                | HostOp::Send { socket: target, .. } if target == handle
                        )
                    })
                    .map(|(id, _)| *id)
                    .collect();
                for id in discarded {
                    self.sim_abandon(id);
                }
                self.wake_parked();
                Ok(())
            }
        }
    }
}
