use std::collections::{BTreeMap, VecDeque};
use std::io::{self, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::os::fd::OwnedFd;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::{Duration, Instant};

use rustix::event::{PollFd, PollFlags};
use rustix::fs::{OFlags, fcntl_getfl, fcntl_setfl};
use rustix::io::Errno;
#[cfg(target_vendor = "apple")]
use rustix::io::{FdFlags, fcntl_getfd, fcntl_setfd};
#[cfg(target_vendor = "apple")]
use rustix::net::socket;
use rustix::net::{AddressFamily, SocketType, connect};
#[cfg(not(target_vendor = "apple"))]
use rustix::net::{SocketFlags, socket_with};

use super::resolve::{CONNECT_LIMIT, Resolved, Waker, admit_all, resolve, timed_out};
use super::{Completion, HostOp, OpId, Reply};
use crate::runtime::files::Handle;
use crate::runtime::network::{self, NetRequest};
use crate::runtime::{READ_CHUNK, gone};

/// Sockets and listeners; the platform's `Os` polls them beside its pipes and children.
#[derive(Default)]
pub(super) struct Net {
    next: Handle,
    listeners: BTreeMap<Handle, TcpListener>,
    sockets: BTreeMap<Handle, TcpStream>,
    pending: Vec<Pending>,
    wake: Option<Wake>,
}

/// A pipe a resolving thread writes to, so its answer ends the host wait like any other completion.
struct Wake {
    read: OwnedFd,
    write: Arc<OwnedFd>,
}

enum Purpose {
    Connect { host: String, private: bool },
    Listen { host: String },
}

enum Pending {
    Resolve {
        op: OpId,
        purpose: Purpose,
        answer: Receiver<Resolved>,
        deadline: Option<Instant>,
    },
    Dial {
        op: OpId,
        host: String,
        private: bool,
        stream: TcpStream,
        remaining: VecDeque<SocketAddr>,
        deadline: Instant,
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
            Self::Resolve { op, .. }
            | Self::Dial { op, .. }
            | Self::Accept { op, .. }
            | Self::Read { op, .. }
            | Self::Write { op, .. } => *op,
        }
    }

    fn handle(&self) -> Option<Handle> {
        match self {
            Self::Resolve { .. } | Self::Dial { .. } => None,
            Self::Accept { listener, .. } => Some(*listener),
            Self::Read { socket, .. } | Self::Write { socket, .. } => Some(*socket),
        }
    }
}

/// What a step of an operation left: an answer, or a wait.
enum Step {
    Done(io::Result<Reply>),
    Wait(Pending),
}

fn waiting(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
    )
}

/// Starts a nonblocking connect; the stream may still be connecting.
fn open(address: SocketAddr) -> io::Result<TcpStream> {
    let family = if address.is_ipv4() {
        AddressFamily::INET
    } else {
        AddressFamily::INET6
    };
    #[cfg(not(target_vendor = "apple"))]
    let fd = socket_with(
        family,
        SocketType::STREAM,
        SocketFlags::CLOEXEC | SocketFlags::NONBLOCK,
        None,
    )?;
    #[cfg(target_vendor = "apple")]
    let fd = {
        let fd = socket(family, SocketType::STREAM, None)?;
        fcntl_setfd(&fd, fcntl_getfd(&fd)? | FdFlags::CLOEXEC)?;
        fcntl_setfl(&fd, fcntl_getfl(&fd)? | OFlags::NONBLOCK)?;
        fd
    };
    match connect(&fd, &address) {
        Ok(()) | Err(Errno::INPROGRESS) => Ok(TcpStream::from(fd)),
        Err(error) => Err(error.into()),
    }
}

impl Net {
    fn waker(&mut self) -> io::Result<Waker> {
        if self.wake.is_none() {
            let (read, write) = io::pipe()?;
            let (read, write): (OwnedFd, OwnedFd) = (read.into(), write.into());
            for fd in [&read, &write] {
                fcntl_setfl(fd, fcntl_getfl(fd)? | OFlags::NONBLOCK)?;
            }
            self.wake = Some(Wake {
                read,
                write: Arc::new(write),
            });
        }
        let write = Arc::clone(&self.wake.as_ref().expect("the pipe was just made").write);
        Ok(Arc::new(move || {
            let _ = rustix::io::write(&*write, &[1]);
        }))
    }

    fn drain_wake(&self) {
        if let Some(wake) = &self.wake {
            let mut sink = [0; 64];
            while matches!(rustix::io::read(&wake.read, &mut sink), Ok(count) if count > 0) {}
        }
    }

    fn adopt(&mut self, stream: TcpStream, peer: SocketAddr) -> Reply {
        self.next += 1;
        self.sockets.insert(self.next, stream);
        Reply::Socket {
            handle: self.next,
            peer: peer.to_string(),
        }
    }

    pub(super) fn request(&mut self, request: &NetRequest) -> io::Result<()> {
        match request {
            NetRequest::Shutdown { socket } => self
                .sockets
                .get(socket)
                .ok_or_else(|| gone(*socket))?
                .shutdown(Shutdown::Write),
            NetRequest::Close { handle } => {
                self.pending
                    .retain(|pending| pending.handle() != Some(*handle));
                self.sockets.remove(handle);
                self.listeners.remove(handle);
                Ok(())
            }
        }
    }

    pub(super) fn start(&mut self, op: OpId, request: &HostOp) -> io::Result<Option<Reply>> {
        let pending = match request {
            HostOp::Connect {
                host,
                port,
                private,
            } => Pending::Resolve {
                op,
                purpose: Purpose::Connect {
                    host: host.clone(),
                    private: *private,
                },
                answer: resolve(host, *port, self.waker()?)?,
                deadline: Some(Instant::now() + CONNECT_LIMIT),
            },
            HostOp::Listen { host, port } => Pending::Resolve {
                op,
                purpose: Purpose::Listen { host: host.clone() },
                answer: resolve(host, *port, self.waker()?)?,
                deadline: None,
            },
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

    /// How long until the soonest connect limit, which the host wait must not outlast.
    pub(super) fn deadline(&self) -> Option<Duration> {
        let now = Instant::now();
        self.pending
            .iter()
            .filter_map(|pending| match pending {
                Pending::Resolve { deadline, .. } => *deadline,
                Pending::Dial { deadline, .. } => Some(*deadline),
                _ => None,
            })
            .min()
            .map(|at| at.saturating_duration_since(now))
    }

    pub(super) fn watch<'net>(&'net self, watched: &mut Vec<PollFd<'net>>) {
        let mut resolving = false;
        for pending in &self.pending {
            match pending {
                Pending::Resolve { .. } => resolving = true,
                Pending::Dial { stream, .. } => {
                    watched.push(PollFd::new(stream, PollFlags::OUT));
                }
                Pending::Accept { listener, .. } => {
                    watched.push(PollFd::new(&self.listeners[listener], PollFlags::IN));
                }
                Pending::Read { socket, .. } => {
                    watched.push(PollFd::new(&self.sockets[socket], PollFlags::IN));
                }
                Pending::Write { socket, .. } => {
                    watched.push(PollFd::new(&self.sockets[socket], PollFlags::OUT));
                }
            }
        }
        if let (true, Some(wake)) = (resolving, &self.wake) {
            watched.push(PollFd::new(&wake.read, PollFlags::IN));
        }
    }

    /// Admits every candidate address, then connects to the first that answers.
    fn dial(
        &mut self,
        op: OpId,
        host: String,
        private: bool,
        addresses: Vec<SocketAddr>,
        deadline: Instant,
    ) -> Step {
        if let Err(error) = admit_all(&host, &addresses, private) {
            return Step::Done(Err(error));
        }
        self.next_candidate(op, host, private, addresses.into(), deadline, None)
    }

    fn next_candidate(
        &mut self,
        op: OpId,
        host: String,
        private: bool,
        mut remaining: VecDeque<SocketAddr>,
        deadline: Instant,
        mut failure: Option<io::Error>,
    ) -> Step {
        while let Some(address) = remaining.pop_front() {
            match open(address) {
                Ok(stream) => {
                    return match Self::reached(&stream) {
                        Ok(Some(peer)) => Step::Done(self.admit_peer(&host, private, stream, peer)),
                        Ok(None) => Step::Wait(Pending::Dial {
                            op,
                            host,
                            private,
                            stream,
                            remaining,
                            deadline,
                        }),
                        Err(error) => {
                            failure = Some(error);
                            continue;
                        }
                    };
                }
                Err(error) => failure = Some(error),
            }
        }
        Step::Done(Err(failure.expect("a candidate was tried")))
    }

    /// The peer once the connect has finished, `None` while it has not, and the reason when it failed.
    fn reached(stream: &TcpStream) -> io::Result<Option<SocketAddr>> {
        if let Some(error) = stream.take_error()? {
            return Err(error);
        }
        match stream.peer_addr() {
            Ok(peer) => Ok(Some(peer)),
            Err(error) if error.kind() == io::ErrorKind::NotConnected => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn admit_peer(
        &mut self,
        host: &str,
        private: bool,
        stream: TcpStream,
        peer: SocketAddr,
    ) -> io::Result<Reply> {
        network::admit(host, peer.ip(), private)?;
        stream.set_nodelay(true)?;
        Ok(self.adopt(stream, peer))
    }

    fn listen_on(&mut self, host: &str, addresses: &[SocketAddr]) -> io::Result<Reply> {
        let address = addresses[0];
        network::admit(host, address.ip(), false)?;
        let listener = TcpListener::bind(address)?;
        listener.set_nonblocking(true)?;
        let port = listener.local_addr()?.port();
        self.next += 1;
        self.listeners.insert(self.next, listener);
        Ok(Reply::Listening {
            handle: self.next,
            port,
        })
    }

    pub(super) fn attempt(&mut self, done: &mut Vec<Completion>) {
        self.drain_wake();
        let now = Instant::now();
        for item in std::mem::take(&mut self.pending) {
            let op = item.op();
            let step = match item {
                Pending::Resolve {
                    op,
                    purpose,
                    answer,
                    deadline,
                } => match answer.try_recv() {
                    Ok(Ok(addresses)) => match purpose {
                        Purpose::Connect { host, private } => {
                            self.dial(op, host, private, addresses, deadline.unwrap_or(now))
                        }
                        Purpose::Listen { host } => Step::Done(self.listen_on(&host, &addresses)),
                    },
                    Ok(Err(error)) => Step::Done(Err(error)),
                    Err(TryRecvError::Empty) if deadline.is_some_and(|at| now >= at) => {
                        Step::Done(Err(timed_out()))
                    }
                    Err(TryRecvError::Empty) => Step::Wait(Pending::Resolve {
                        op,
                        purpose,
                        answer,
                        deadline,
                    }),
                    Err(TryRecvError::Disconnected) => {
                        Step::Done(Err(io::Error::other("the lookup ended")))
                    }
                },
                Pending::Dial {
                    op,
                    host,
                    private,
                    stream,
                    remaining,
                    deadline,
                } => match Self::reached(&stream) {
                    Ok(Some(peer)) => Step::Done(self.admit_peer(&host, private, stream, peer)),
                    Ok(None) if now >= deadline => Step::Done(Err(timed_out())),
                    Ok(None) => Step::Wait(Pending::Dial {
                        op,
                        host,
                        private,
                        stream,
                        remaining,
                        deadline,
                    }),
                    Err(error) if remaining.is_empty() => Step::Done(Err(error)),
                    Err(error) => {
                        self.next_candidate(op, host, private, remaining, deadline, Some(error))
                    }
                },
                Pending::Accept { op, listener } => match self.listeners.get(&listener) {
                    None => Step::Done(Err(gone(listener))),
                    Some(bound) => match bound.accept() {
                        Ok((stream, peer)) => Step::Done(
                            stream
                                .set_nonblocking(true)
                                .and_then(|()| stream.set_nodelay(true))
                                .map(|()| self.adopt(stream, peer)),
                        ),
                        Err(error) if waiting(&error) => {
                            Step::Wait(Pending::Accept { op, listener })
                        }
                        Err(error) => Step::Done(Err(error)),
                    },
                },
                Pending::Read {
                    op,
                    socket,
                    mut buffer,
                } => match self.sockets.get_mut(&socket) {
                    None => Step::Done(Err(gone(socket))),
                    Some(stream) => match stream.read(&mut buffer) {
                        Ok(count) => Step::Done(Ok(Reply::Bytes(buffer[..count].to_vec()))),
                        Err(error) if waiting(&error) => {
                            Step::Wait(Pending::Read { op, socket, buffer })
                        }
                        Err(error) => Step::Done(Err(error)),
                    },
                },
                Pending::Write { op, socket, bytes } => match self.sockets.get_mut(&socket) {
                    None => Step::Done(Err(gone(socket))),
                    Some(stream) => match stream.write(&bytes) {
                        Ok(count) => Step::Done(Ok(Reply::Count(count as u64))),
                        Err(error) if waiting(&error) => {
                            Step::Wait(Pending::Write { op, socket, bytes })
                        }
                        Err(error) => Step::Done(Err(error)),
                    },
                },
            };
            match step {
                Step::Done(result) => done.push(Completion { op, result }),
                Step::Wait(pending) => self.pending.push(pending),
            }
        }
    }

    pub(super) fn finish(&mut self) {
        self.pending.clear();
        self.sockets.clear();
        self.listeners.clear();
    }
}
