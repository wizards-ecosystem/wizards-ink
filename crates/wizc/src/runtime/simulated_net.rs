use std::collections::{BTreeMap, VecDeque};
use std::io;
use std::net::IpAddr;

use super::files::Handle;
use super::host::{HostOp, OpId, Reply};
use super::network::{self, NetOutcome, NetReply, NetRequest};
use super::{Fault, SimulationDriver};

const FIRST_PORT: u16 = 40_000;

#[derive(Debug)]
struct Stream {
    incoming: VecDeque<Vec<u8>>,
    delay_ms: u64,
    transcript: usize,
}

/// What the world's network has done so far: how often each name resolved and each endpoint was reached, and what the program sent.
#[derive(Debug, Default)]
pub(super) struct State {
    resolutions: BTreeMap<String, usize>,
    reached: BTreeMap<(IpAddr, u16), usize>,
    taken: Vec<bool>,
    next_port: u16,
    listeners: BTreeMap<Handle, u16>,
    streams: BTreeMap<Handle, Stream>,
    transcripts: Vec<(String, Vec<u8>)>,
}

impl State {
    pub(super) fn open_handles(&self) -> usize {
        self.listeners.len() + self.streams.len()
    }
}

fn gone(handle: Handle) -> io::Error {
    io::Error::new(io::ErrorKind::NotFound, format!("no open handle #{handle}"))
}

impl SimulationDriver {
    /// What the program wrote to each connection, in the order the connections were made.
    pub fn network_transcripts(&self) -> &[(String, Vec<u8>)] {
        &self.simulated_net.transcripts
    }

    /// How long a submitted network operation takes, and the scripted client an accept will meet.
    pub(super) fn net_timing(&mut self, op: &HostOp) -> (u64, Option<usize>) {
        match op {
            HostOp::Accept { listener } => {
                let port = self.simulated_net.listeners.get(listener).copied();
                let found = self.next_client(port);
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
            HostOp::Connect { host, .. } => (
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

    fn next_client(&self, port: Option<u16>) -> Option<usize> {
        let port = port?;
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

    fn open_stream(&mut self, peer: &str, chunks: &[String], delay_ms: u64) -> Handle {
        let handle = self.sim_handle();
        self.simulated_net
            .transcripts
            .push((peer.to_string(), Vec::new()));
        let stream = Stream {
            incoming: chunks
                .iter()
                .map(|chunk| chunk.as_bytes().to_vec())
                .collect(),
            delay_ms,
            transcript: self.simulated_net.transcripts.len() - 1,
        };
        self.simulated_net.streams.insert(handle, stream);
        handle
    }

    fn net_connect(&mut self, host: &str, port: u16) -> io::Result<Reply> {
        let candidates = self.resolve_host(host)?;
        for address in &candidates {
            network::admit(host, *address)?;
        }
        for address in candidates {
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
            network::admit(host, address)?;
            let peer = format!("{address}:{port}");
            let handle = self.open_stream(&peer, &server.response, server.delay_ms);
            return Ok(Reply::Socket { handle, peer });
        }
        Err(io::Error::new(
            io::ErrorKind::ConnectionRefused,
            format!("{host}:{port}: connection refused"),
        ))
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
            HostOp::Connect { host, port } => self.net_connect(&host, port),
            HostOp::Accept { listener } => {
                if !self.simulated_net.listeners.contains_key(&listener) {
                    return Err(gone(listener));
                }
                let index = claim.ok_or_else(|| gone(listener))?;
                let client = self.network.clients[index].clone();
                let peer = format!("client-{index}");
                let handle = self.open_stream(&peer, &client.request, client.delay_ms);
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
            HostOp::Send { socket, bytes } => {
                let stream = self
                    .simulated_net
                    .streams
                    .get(&socket)
                    .ok_or_else(|| gone(socket))?;
                let accepted = bytes
                    .len()
                    .min(usize::try_from(limit).unwrap_or(usize::MAX));
                let transcript = stream.transcript;
                self.simulated_net.transcripts[transcript]
                    .1
                    .extend_from_slice(&bytes[..accepted]);
                Ok(Reply::Count(accepted as u64))
            }
            _ => unreachable!("only network operations reach the network"),
        }
    }

    pub(super) fn sim_network(&mut self, request: &NetRequest) -> NetOutcome {
        match request {
            NetRequest::Listen { host, port } => {
                let address = *self.resolve_host(host)?.first().ok_or_else(|| {
                    io::Error::new(io::ErrorKind::NotFound, format!("{host}: no address"))
                })?;
                network::admit(host, address)?;
                let port = if *port == 0 {
                    self.simulated_net.next_port = self.simulated_net.next_port.max(FIRST_PORT);
                    let chosen = self.simulated_net.next_port;
                    self.simulated_net.next_port += 1;
                    chosen
                } else {
                    *port
                };
                if self
                    .simulated_net
                    .listeners
                    .values()
                    .any(|bound| *bound == port)
                {
                    return Err(io::Error::new(
                        io::ErrorKind::AddrInUse,
                        format!("port {port} is in use"),
                    ));
                }
                let listener = self.sim_handle();
                self.simulated_net.listeners.insert(listener, port);
                Ok(NetReply::Listening { listener, port })
            }
            NetRequest::Shutdown { socket } => {
                if self.simulated_net.streams.contains_key(socket) {
                    Ok(NetReply::Done)
                } else {
                    Err(gone(*socket))
                }
            }
            NetRequest::Close { handle } => {
                self.simulated_net.streams.remove(handle);
                self.simulated_net.listeners.remove(handle);
                self.scripted.outstanding.retain(|_: &OpId, outstanding| {
                    !matches!(
                        &outstanding.op,
                        HostOp::Accept { listener: target }
                            | HostOp::Recv { socket: target, .. }
                            | HostOp::Send { socket: target, .. } if target == handle
                    )
                });
                Ok(NetReply::Done)
            }
        }
    }
}
