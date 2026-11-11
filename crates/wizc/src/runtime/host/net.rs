use std::collections::BTreeMap;
use std::io::{self, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream, ToSocketAddrs};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::Duration;

use super::{Completion, HostOp, OpId, READ_CHUNK, Reply};
use crate::runtime::files::Handle;
use crate::runtime::network::{self, NetReply, NetRequest};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);

type Connected = io::Result<(TcpStream, SocketAddr)>;

/// Sockets and listeners; the platform's `Os` polls them beside its pipes and children.
#[derive(Default)]
pub(super) struct Net {
    next: Handle,
    listeners: BTreeMap<Handle, TcpListener>,
    sockets: BTreeMap<Handle, TcpStream>,
    pending: Vec<Pending>,
}

enum Pending {
    Connect {
        op: OpId,
        done: Receiver<Connected>,
    },
    Accept {
        op: OpId,
        listener: Handle,
    },
    Read {
        op: OpId,
        socket: Handle,
        buffer: Vec<u8>,
    },
    Write {
        op: OpId,
        socket: Handle,
        bytes: Vec<u8>,
    },
}

impl Pending {
    fn op(&self) -> OpId {
        match self {
            Self::Connect { op, .. }
            | Self::Accept { op, .. }
            | Self::Read { op, .. }
            | Self::Write { op, .. } => *op,
        }
    }

    fn handle(&self) -> Option<Handle> {
        match self {
            Self::Connect { .. } => None,
            Self::Accept { listener, .. } => Some(*listener),
            Self::Read { socket, .. } | Self::Write { socket, .. } => Some(*socket),
        }
    }
}

fn gone(handle: Handle) -> io::Error {
    io::Error::new(io::ErrorKind::NotFound, format!("no open handle #{handle}"))
}

fn waiting(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
    )
}

/// Resolves, admits every candidate address, connects, and admits the peer it reached; each step blocks, so a thread runs them.
fn connect(host: &str, port: u16) -> Connected {
    let candidates: Vec<SocketAddr> = match network::literal(host) {
        Some(address) => vec![SocketAddr::new(address, port)],
        None => (host, port)
            .to_socket_addrs()
            .map_err(|error| io::Error::new(io::ErrorKind::NotFound, format!("{host}: {error}")))?
            .collect(),
    };
    if candidates.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("{host}: no address"),
        ));
    }
    for candidate in &candidates {
        network::admit(host, candidate.ip())?;
    }
    let mut failure = None;
    for candidate in candidates {
        match TcpStream::connect_timeout(&candidate, CONNECT_TIMEOUT) {
            Ok(stream) => {
                let peer = stream.peer_addr()?;
                network::admit(host, peer.ip())?;
                stream.set_nonblocking(true)?;
                stream.set_nodelay(true)?;
                return Ok((stream, peer));
            }
            Err(error) => failure = Some(error),
        }
    }
    Err(failure.expect("a candidate was tried"))
}

impl Net {
    fn adopt(&mut self, stream: TcpStream, peer: SocketAddr) -> Reply {
        self.next += 1;
        self.sockets.insert(self.next, stream);
        Reply::Socket {
            handle: self.next,
            peer: peer.to_string(),
        }
    }

    pub(super) fn request(&mut self, request: &NetRequest) -> io::Result<NetReply> {
        match request {
            NetRequest::Listen { host, port } => {
                let address = match network::literal(host) {
                    Some(address) => SocketAddr::new(address, *port),
                    None => {
                        let found = (host.as_str(), *port)
                            .to_socket_addrs()
                            .map_err(|error| {
                                io::Error::new(
                                    io::ErrorKind::NotFound,
                                    format!("{host}: {error}"),
                                )
                            })?
                            .next();
                        found.ok_or_else(|| {
                            io::Error::new(io::ErrorKind::NotFound, format!("{host}: no address"))
                        })?
                    }
                };
                network::admit(host, address.ip())?;
                let listener = TcpListener::bind(address)?;
                listener.set_nonblocking(true)?;
                let port = listener.local_addr()?.port();
                self.next += 1;
                self.listeners.insert(self.next, listener);
                Ok(NetReply::Listening {
                    listener: self.next,
                    port,
                })
            }
            NetRequest::Shutdown { socket } => {
                let stream = self.sockets.get(socket).ok_or_else(|| gone(*socket))?;
                stream.shutdown(Shutdown::Write)?;
                Ok(NetReply::Done)
            }
            NetRequest::Close { handle } => {
                self.pending.retain(|pending| pending.handle() != Some(*handle));
                self.sockets.remove(handle);
                self.listeners.remove(handle);
                Ok(NetReply::Done)
            }
        }
    }

    pub(super) fn start(&mut self, op: OpId, request: &HostOp) -> io::Result<Option<Reply>> {
        let pending = match request {
            HostOp::Connect { host, port } => {
                let (sender, done) = channel();
                let (host, port) = (host.clone(), *port);
                std::thread::Builder::new()
                    .name("wizzy-connect".to_string())
                    .spawn(move || {
                        let _ = sender.send(connect(&host, port));
                    })?;
                Pending::Connect { op, done }
            }
            HostOp::Accept { listener } => {
                self.listeners
                    .get(listener)
                    .ok_or_else(|| gone(*listener))?;
                Pending::Accept {
                    op,
                    listener: *listener,
                }
            }
            HostOp::Recv { socket, max } => {
                self.sockets.get(socket).ok_or_else(|| gone(*socket))?;
                Pending::Read {
                    op,
                    socket: *socket,
                    buffer: vec![0; (*max).min(READ_CHUNK) as usize],
                }
            }
            HostOp::Send { socket, bytes } => {
                self.sockets.get(socket).ok_or_else(|| gone(*socket))?;
                Pending::Write {
                    op,
                    socket: *socket,
                    bytes: bytes.clone(),
                }
            }
            _ => unreachable!("only network operations reach the network"),
        };
        self.pending.push(pending);
        Ok(None)
    }

    pub(super) fn abandon(&mut self, op: OpId) {
        self.pending.retain(|pending| pending.op() != op);
    }

    pub(super) fn pending(&self) -> usize {
        self.pending.len()
    }

    pub(super) fn open_handles(&self) -> usize {
        self.sockets.len() + self.listeners.len()
    }

    /// Whether a connect is running on its thread, which no descriptor wakes.
    #[cfg(unix)]
    pub(super) fn ticking(&self) -> bool {
        self.pending
            .iter()
            .any(|pending| matches!(pending, Pending::Connect { .. }))
    }

    #[cfg(unix)]
    pub(super) fn watch<'net>(
        &'net self,
        watched: &mut Vec<rustix::event::PollFd<'net>>,
    ) {
        use rustix::event::{PollFd, PollFlags};
        for pending in &self.pending {
            match pending {
                Pending::Accept { listener, .. } => {
                    watched.push(PollFd::new(&self.listeners[listener], PollFlags::IN));
                }
                Pending::Read { socket, .. } => {
                    watched.push(PollFd::new(&self.sockets[socket], PollFlags::IN));
                }
                Pending::Write { socket, .. } => {
                    watched.push(PollFd::new(&self.sockets[socket], PollFlags::OUT));
                }
                Pending::Connect { .. } => {}
            }
        }
    }

    pub(super) fn attempt(&mut self, done: &mut Vec<Completion>) {
        for mut item in std::mem::take(&mut self.pending) {
            let outcome = match &mut item {
                Pending::Connect { done: ready, .. } => match ready.try_recv() {
                    Ok(Ok((stream, peer))) => Some(Ok(self.adopt(stream, peer))),
                    Ok(Err(error)) => Some(Err(error)),
                    Err(TryRecvError::Empty) => None,
                    Err(TryRecvError::Disconnected) => {
                        Some(Err(io::Error::other("the connection attempt ended")))
                    }
                },
                Pending::Accept { listener, .. } => match self.listeners.get(listener) {
                    None => Some(Err(gone(*listener))),
                    Some(bound) => match bound.accept() {
                        Ok((stream, peer)) => Some(
                            stream
                                .set_nonblocking(true)
                                .and_then(|()| stream.set_nodelay(true))
                                .map(|()| self.adopt(stream, peer)),
                        ),
                        Err(error) if waiting(&error) => None,
                        Err(error) => Some(Err(error)),
                    },
                },
                Pending::Read { socket, buffer, .. } => match self.sockets.get_mut(socket) {
                    None => Some(Err(gone(*socket))),
                    Some(stream) => match stream.read(buffer) {
                        Ok(count) => Some(Ok(Reply::Bytes(buffer[..count].to_vec()))),
                        Err(error) if waiting(&error) => None,
                        Err(error) => Some(Err(error)),
                    },
                },
                Pending::Write { socket, bytes, .. } => match self.sockets.get_mut(socket) {
                    None => Some(Err(gone(*socket))),
                    Some(stream) => match stream.write(bytes) {
                        Ok(count) => Some(Ok(Reply::Count(count as u64))),
                        Err(error) if waiting(&error) => None,
                        Err(error) => Some(Err(error)),
                    },
                },
            };
            match outcome {
                Some(result) => done.push(Completion {
                    op: item.op(),
                    result,
                }),
                None => self.pending.push(item),
            }
        }
    }

    pub(super) fn finish(&mut self) {
        self.pending.clear();
        self.sockets.clear();
        self.listeners.clear();
    }
}
