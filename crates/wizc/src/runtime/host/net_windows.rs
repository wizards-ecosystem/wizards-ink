use std::collections::{BTreeMap, HashMap, VecDeque};
use std::ffi::c_void;
use std::io;
use std::mem::{MaybeUninit, size_of, zeroed};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::os::windows::io::{AsRawSocket, FromRawSocket, OwnedSocket};
use std::ptr::{null, null_mut};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::sync::{Arc, Once};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{ERROR_IO_PENDING, HANDLE};
use windows_sys::Win32::Networking::WinSock::{
    AF_INET, AF_INET6, INVALID_SOCKET, IPPROTO_TCP, LPFN_ACCEPTEX, LPFN_CONNECTEX,
    SIO_GET_EXTENSION_FUNCTION_POINTER, SO_UPDATE_ACCEPT_CONTEXT, SO_UPDATE_CONNECT_CONTEXT,
    SOCK_STREAM, SOCKADDR, SOCKADDR_STORAGE, SOCKET, SOCKET_ERROR, SOL_SOCKET, WSA_FLAG_OVERLAPPED,
    WSABUF, WSADATA, WSAGetLastError, WSAGetOverlappedResult, WSAID_ACCEPTEX, WSAID_CONNECTEX,
    WSAIoctl, WSARecv, WSASend, WSASocketW, WSAStartup, bind, setsockopt,
};
use windows_sys::Win32::System::IO::{
    CancelIoEx, CreateIoCompletionPort, OVERLAPPED, PostQueuedCompletionStatus,
};
use windows_sys::core::GUID;

use super::resolve::{Resolved, Waker, resolve};
use super::{Completion, HostOp, OpId, READ_CHUNK, Reply};
use crate::runtime::files::Handle;
use crate::runtime::network::{self, NetRequest};

/// The completion key of a socket's packets.
pub(super) const NET_KEY: usize = 1 << 61;
/// The completion key of the packet a finished lookup posts.
pub(super) const WAKE_KEY: usize = 1 << 60;

/// How long a connect may take, resolution included.
const CONNECT_LIMIT: Duration = Duration::from_secs(30);
const ADDRESS_ROOM: usize = size_of::<SOCKADDR_STORAGE>() + 16;

/// Sockets and listeners on the process's completion port: every wake is a packet, and nothing polls.
#[derive(Default)]
pub(super) struct Net {
    next: Handle,
    listeners: BTreeMap<Handle, TcpListener>,
    sockets: BTreeMap<Handle, TcpStream>,
    resolving: Vec<Resolving>,
    flights: HashMap<usize, Box<Flight>>,
}

enum Purpose {
    Connect,
    Listen,
}

struct Resolving {
    op: OpId,
    host: String,
    purpose: Purpose,
    answer: Receiver<Resolved>,
    deadline: Option<Instant>,
}

enum Kind {
    Connect {
        host: String,
        socket: Option<OwnedSocket>,
        remaining: VecDeque<SocketAddr>,
        deadline: Instant,
        expired: bool,
    },
    Accept {
        listener: Handle,
        accepted: Option<OwnedSocket>,
    },
    Read,
    Write,
}

/// One overlapped operation; the system owns the buffer and the OVERLAPPED until its packet arrives.
#[repr(C)]
struct Flight {
    overlapped: OVERLAPPED,
    op: Option<OpId>,
    socket: usize,
    kind: Kind,
    buffer: Vec<u8>,
}

fn startup() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        // SAFETY: WSADATA is plain output data and version 2.2 is the one this file is written against.
        let mut data: WSADATA = unsafe { zeroed() };
        // SAFETY: as above, and `data` outlives the call.
        unsafe { WSAStartup(0x0202, &raw mut data) };
    });
}

fn wsa_error() -> io::Error {
    // SAFETY: reading the calling thread's last socket error has no preconditions.
    io::Error::from_raw_os_error(unsafe { WSAGetLastError() })
}

fn pending_error() -> bool {
    // SAFETY: as above.
    unsafe { WSAGetLastError() == ERROR_IO_PENDING as i32 }
}

fn gone(handle: Handle) -> io::Error {
    io::Error::new(io::ErrorKind::NotFound, format!("no open handle #{handle}"))
}

fn timed_out() -> io::Error {
    io::Error::new(io::ErrorKind::TimedOut, "the connect took too long")
}

/// A `sockaddr_in` or `sockaddr_in6` for `address`, and the length of the part that is set.
fn raw_address(address: SocketAddr) -> (SOCKADDR_STORAGE, i32) {
    let (bytes, length) = address_bytes(address);
    // SAFETY: a zeroed SOCKADDR_STORAGE is valid.
    let mut storage: SOCKADDR_STORAGE = unsafe { zeroed() };
    // SAFETY: the copy stays inside both the bytes and the storage, which holds any address.
    unsafe {
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), (&raw mut storage).cast::<u8>(), bytes.len());
    }
    (storage, length)
}

fn address_bytes(address: SocketAddr) -> ([u8; 28], i32) {
    let mut bytes = [0u8; 28];
    bytes[2..4].copy_from_slice(&address.port().to_be_bytes());
    match address {
        SocketAddr::V4(v4) => {
            bytes[..2].copy_from_slice(&AF_INET.to_ne_bytes());
            bytes[4..8].copy_from_slice(&v4.ip().octets());
            (bytes, 16)
        }
        SocketAddr::V6(v6) => {
            bytes[..2].copy_from_slice(&AF_INET6.to_ne_bytes());
            bytes[4..8].copy_from_slice(&v6.flowinfo().to_ne_bytes());
            bytes[8..24].copy_from_slice(&v6.ip().octets());
            bytes[24..28].copy_from_slice(&v6.scope_id().to_ne_bytes());
            (bytes, 28)
        }
    }
}

/// An overlapped TCP socket in `port`'s completion queue, for the family of `address`.
fn new_socket(port: HANDLE, address: SocketAddr) -> io::Result<OwnedSocket> {
    let family = if address.is_ipv4() { AF_INET } else { AF_INET6 };
    // SAFETY: creating a socket takes no existing resource.
    let raw = unsafe {
        WSASocketW(
            i32::from(family),
            SOCK_STREAM,
            IPPROTO_TCP,
            null(),
            0,
            WSA_FLAG_OVERLAPPED,
        )
    };
    if raw == INVALID_SOCKET {
        return Err(wsa_error());
    }
    // SAFETY: the system just returned this socket and nothing else owns it.
    let socket = unsafe { OwnedSocket::from_raw_socket(raw as u64) };
    associate(port, &socket)?;
    Ok(socket)
}

fn associate(port: HANDLE, socket: &impl AsRawSocket) -> io::Result<()> {
    // SAFETY: the socket is live and the port is the process's own.
    let joined =
        unsafe { CreateIoCompletionPort(socket.as_raw_socket() as HANDLE, port, NET_KEY, 0) };
    if joined.is_null() {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

fn extension<T>(socket: SOCKET, guid: GUID) -> io::Result<T> {
    let mut found = MaybeUninit::<T>::zeroed();
    let mut returned = 0u32;
    // SAFETY: the input is the GUID, the output has room for one function pointer, and no OVERLAPPED is used.
    let status = unsafe {
        WSAIoctl(
            socket,
            SIO_GET_EXTENSION_FUNCTION_POINTER,
            (&raw const guid).cast::<c_void>(),
            size_of::<GUID>() as u32,
            found.as_mut_ptr().cast::<c_void>(),
            size_of::<T>() as u32,
            &raw mut returned,
            null_mut(),
            None,
        )
    };
    if status == SOCKET_ERROR {
        return Err(wsa_error());
    }
    // SAFETY: the call stored the function pointer.
    Ok(unsafe { found.assume_init() })
}

fn result_of(flight: &Flight) -> io::Result<u32> {
    let mut count = 0u32;
    let mut flags = 0u32;
    // SAFETY: the operation was reported complete, so its socket and OVERLAPPED are valid.
    let ok = unsafe {
        WSAGetOverlappedResult(
            flight.socket as SOCKET,
            &raw const flight.overlapped,
            &raw mut count,
            0,
            &raw mut flags,
        )
    };
    if ok == 0 { Err(wsa_error()) } else { Ok(count) }
}

impl Net {
    fn waker(port: HANDLE) -> Waker {
        let port = port as usize;
        Arc::new(move || {
            // SAFETY: posting a packet to the port wakes its waiter; a closed port only fails.
            unsafe { PostQueuedCompletionStatus(port as HANDLE, 0, WAKE_KEY, null_mut()) };
        })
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
                let raw = self
                    .sockets
                    .remove(handle)
                    .map(|stream| stream.as_raw_socket())
                    .or_else(|| {
                        self.listeners
                            .remove(handle)
                            .map(|listener| listener.as_raw_socket())
                    });
                if let Some(raw) = raw {
                    for flight in self
                        .flights
                        .values_mut()
                        .filter(|flight| flight.socket == raw as usize)
                    {
                        flight.op = None;
                    }
                }
                Ok(())
            }
        }
    }

    pub(super) fn start(
        &mut self,
        port: HANDLE,
        op: OpId,
        request: &HostOp,
    ) -> io::Result<Option<Reply>> {
        startup();
        match request {
            HostOp::Connect { host, port: to } => {
                self.resolving.push(Resolving {
                    op,
                    host: host.clone(),
                    purpose: Purpose::Connect,
                    answer: resolve(host, *to, Self::waker(port))?,
                    deadline: Some(Instant::now() + CONNECT_LIMIT),
                });
                Ok(None)
            }
            HostOp::Listen { host, port: at } => {
                self.resolving.push(Resolving {
                    op,
                    host: host.clone(),
                    purpose: Purpose::Listen,
                    answer: resolve(host, *at, Self::waker(port))?,
                    deadline: None,
                });
                Ok(None)
            }
            HostOp::Accept { listener } => {
                let bound = self
                    .listeners
                    .get(listener)
                    .ok_or_else(|| gone(*listener))?;
                let local = bound.local_addr()?;
                let accepted = new_socket(port, local)?;
                let mut flight = Flight::new(
                    op,
                    bound.as_raw_socket() as usize,
                    Kind::Accept {
                        listener: *listener,
                        accepted: None,
                    },
                    vec![0; 2 * ADDRESS_ROOM],
                );
                let accept: LPFN_ACCEPTEX =
                    extension(bound.as_raw_socket() as SOCKET, WSAID_ACCEPTEX)?;
                let accept = accept.ok_or_else(|| io::Error::from(io::ErrorKind::Unsupported))?;
                let mut received = 0u32;
                let target = accepted.as_raw_socket() as SOCKET;
                let overlapped: *mut OVERLAPPED = &raw mut flight.overlapped;
                // SAFETY: the buffer and the OVERLAPPED live in the boxed flight, which stays in `flights`
                // until the system reports the operation complete.
                let started = unsafe {
                    accept(
                        flight.socket as SOCKET,
                        target,
                        flight.buffer.as_mut_ptr().cast(),
                        0,
                        ADDRESS_ROOM as u32,
                        ADDRESS_ROOM as u32,
                        &raw mut received,
                        overlapped,
                    )
                };
                if started == 0 && !pending_error() {
                    return Err(wsa_error());
                }
                if let Kind::Accept { accepted: slot, .. } = &mut flight.kind {
                    *slot = Some(accepted);
                }
                self.flights
                    .insert(&raw const flight.overlapped as usize, flight);
                Ok(None)
            }
            HostOp::Recv { socket, max } => {
                let raw = self
                    .sockets
                    .get(socket)
                    .ok_or_else(|| gone(*socket))?
                    .as_raw_socket();
                let buffer = vec![0; (*max).min(READ_CHUNK) as usize];
                self.transfer(op, raw, Kind::Read, buffer)
            }
            HostOp::Send { socket, bytes } => {
                let raw = self
                    .sockets
                    .get(socket)
                    .ok_or_else(|| gone(*socket))?
                    .as_raw_socket();
                self.transfer(op, raw, Kind::Write, bytes.clone())
            }
            _ => unreachable!("only network operations reach the network"),
        }
    }

    fn transfer(
        &mut self,
        op: OpId,
        raw: u64,
        kind: Kind,
        buffer: Vec<u8>,
    ) -> io::Result<Option<Reply>> {
        let writing = matches!(kind, Kind::Write);
        let mut flight = Flight::new(op, raw as usize, kind, buffer);
        let mut area = WSABUF {
            len: flight.buffer.len() as u32,
            buf: flight.buffer.as_mut_ptr(),
        };
        let mut flags = 0u32;
        let overlapped: *mut OVERLAPPED = &raw mut flight.overlapped;
        // SAFETY: the buffer and the OVERLAPPED live in the boxed flight, which stays in `flights` until the
        // system reports the operation complete.
        let started = unsafe {
            if writing {
                WSASend(
                    raw as SOCKET,
                    &raw const area,
                    1,
                    null_mut(),
                    0,
                    overlapped,
                    None,
                )
            } else {
                WSARecv(
                    raw as SOCKET,
                    &raw mut area,
                    1,
                    null_mut(),
                    &raw mut flags,
                    overlapped,
                    None,
                )
            }
        };
        if started == SOCKET_ERROR && !pending_error() {
            return Err(wsa_error());
        }
        self.flights
            .insert(&raw const flight.overlapped as usize, flight);
        Ok(None)
    }

    pub(super) fn abandon(&mut self, op: OpId) {
        self.resolving.retain(|resolving| resolving.op != op);
        for flight in self
            .flights
            .values_mut()
            .filter(|flight| flight.op == Some(op))
        {
            flight.op = None;
            flight.cancel();
        }
    }

    pub(super) fn pending(&self) -> usize {
        self.resolving.len()
            + self
                .flights
                .values()
                .filter(|flight| flight.op.is_some())
                .count()
    }

    pub(super) fn open_handles(&self) -> usize {
        self.sockets.len() + self.listeners.len()
    }

    pub(super) fn in_flight(&self) -> usize {
        self.flights.len()
    }

    /// Drops a flight whose packet arrived while the machine was shutting down.
    pub(super) fn discard(&mut self, overlapped: usize) {
        self.flights.remove(&overlapped);
    }

    pub(super) fn forget(&mut self) {
        for (_, leaked) in std::mem::take(&mut self.flights) {
            std::mem::forget(leaked);
        }
    }

    /// How long until the soonest connect limit, which the host wait must not outlast.
    pub(super) fn deadline(&self) -> Option<Duration> {
        let now = Instant::now();
        let resolving = self
            .resolving
            .iter()
            .filter_map(|resolving| resolving.deadline);
        let dialing = self
            .flights
            .values()
            .filter_map(|flight| match &flight.kind {
                Kind::Connect {
                    deadline,
                    expired: false,
                    ..
                } if flight.op.is_some() => Some(*deadline),
                _ => None,
            });
        resolving
            .chain(dialing)
            .min()
            .map(|at| at.saturating_duration_since(now))
    }

    /// Takes the answers of finished lookups and cancels the connects that ran out of time.
    pub(super) fn attempt(&mut self, port: HANDLE, done: &mut Vec<Completion>) {
        let now = Instant::now();
        for flight in self.flights.values_mut() {
            if let Kind::Connect {
                deadline, expired, ..
            } = &mut flight.kind
                && flight.op.is_some()
                && !*expired
                && now >= *deadline
            {
                *expired = true;
                flight.cancel();
            }
        }
        for resolving in std::mem::take(&mut self.resolving) {
            let Resolving {
                op,
                host,
                purpose,
                answer,
                deadline,
            } = resolving;
            let outcome = match answer.try_recv() {
                Ok(Ok(addresses)) => Some(match purpose {
                    Purpose::Connect => {
                        self.dial(port, op, &host, addresses, deadline.unwrap_or(now))
                    }
                    Purpose::Listen => Some(self.listen_on(port, &host, &addresses)),
                }),
                Ok(Err(error)) => Some(Some(Err(error))),
                Err(TryRecvError::Empty) if deadline.is_some_and(|at| now >= at) => {
                    Some(Some(Err(timed_out())))
                }
                Err(TryRecvError::Empty) => None,
                Err(TryRecvError::Disconnected) => {
                    Some(Some(Err(io::Error::other("the lookup ended"))))
                }
            };
            match outcome {
                None => self.resolving.push(Resolving {
                    op,
                    host,
                    purpose,
                    answer,
                    deadline,
                }),
                Some(Some(result)) => done.push(Completion { op, result }),
                Some(None) => {}
            }
        }
    }

    fn listen_on(
        &mut self,
        port: HANDLE,
        host: &str,
        addresses: &[SocketAddr],
    ) -> io::Result<Reply> {
        let address = addresses[0];
        network::admit(host, address.ip())?;
        let listener = TcpListener::bind(address)?;
        associate(port, &listener)?;
        let bound = listener.local_addr()?.port();
        self.next += 1;
        self.listeners.insert(self.next, listener);
        Ok(Reply::Listening {
            handle: self.next,
            port: bound,
        })
    }

    /// Admits every candidate address, then starts a connect to the first that takes one; `None` means it is in flight.
    fn dial(
        &mut self,
        port: HANDLE,
        op: OpId,
        host: &str,
        addresses: Vec<SocketAddr>,
        deadline: Instant,
    ) -> Option<io::Result<Reply>> {
        for address in &addresses {
            if let Err(error) = network::admit(host, address.ip()) {
                return Some(Err(error));
            }
        }
        self.next_candidate(port, op, host, addresses.into(), deadline, None)
    }

    fn next_candidate(
        &mut self,
        port: HANDLE,
        op: OpId,
        host: &str,
        mut remaining: VecDeque<SocketAddr>,
        deadline: Instant,
        mut failure: Option<io::Error>,
    ) -> Option<io::Result<Reply>> {
        while let Some(address) = remaining.pop_front() {
            match self.connect_ex(port, op, host, address, &remaining, deadline) {
                Ok(()) => return None,
                Err(error) => failure = Some(error),
            }
        }
        Some(Err(failure.expect("a candidate was tried")))
    }

    fn connect_ex(
        &mut self,
        port: HANDLE,
        op: OpId,
        host: &str,
        address: SocketAddr,
        remaining: &VecDeque<SocketAddr>,
        deadline: Instant,
    ) -> io::Result<()> {
        let socket = new_socket(port, address)?;
        let raw = socket.as_raw_socket() as SOCKET;
        let wildcard = if address.is_ipv4() {
            SocketAddr::from(([0, 0, 0, 0], 0))
        } else {
            SocketAddr::from(([0u16; 8], 0))
        };
        let (local, local_length) = raw_address(wildcard);
        // SAFETY: the socket is live and the address bytes are a well-formed sockaddr of the stated length.
        if unsafe { bind(raw, (&raw const local).cast::<SOCKADDR>(), local_length) } == SOCKET_ERROR
        {
            return Err(wsa_error());
        }
        let connect: LPFN_CONNECTEX = extension(raw, WSAID_CONNECTEX)?;
        let connect = connect.ok_or_else(|| io::Error::from(io::ErrorKind::Unsupported))?;
        let (target, length) = raw_address(address);
        let mut flight = Flight::new(
            op,
            raw as usize,
            Kind::Connect {
                host: host.to_string(),
                socket: None,
                remaining: remaining.clone(),
                deadline,
                expired: false,
            },
            Vec::new(),
        );
        let overlapped: *mut OVERLAPPED = &raw mut flight.overlapped;
        // SAFETY: the OVERLAPPED lives in the boxed flight, which stays in `flights` until the system reports
        // the operation complete, and the target bytes are only read during the call.
        let started = unsafe {
            connect(
                raw,
                (&raw const target).cast::<SOCKADDR>(),
                length,
                null(),
                0,
                null_mut(),
                overlapped,
            )
        };
        if started == 0 && !pending_error() {
            return Err(wsa_error());
        }
        if let Kind::Connect { socket: slot, .. } = &mut flight.kind {
            *slot = Some(socket);
        }
        self.flights
            .insert(&raw const flight.overlapped as usize, flight);
        Ok(())
    }

    /// Turns the packet of one finished operation into its completion.
    pub(super) fn complete(&mut self, port: HANDLE, overlapped: usize, done: &mut Vec<Completion>) {
        let Some(mut flight) = self.flights.remove(&overlapped) else {
            return;
        };
        let Some(op) = flight.op else {
            return;
        };
        let outcome = result_of(&flight);
        let kind = std::mem::replace(&mut flight.kind, Kind::Read);
        let result = match kind {
            Kind::Read => {
                outcome.map(|count| Reply::Bytes(flight.buffer[..count as usize].to_vec()))
            }
            Kind::Write => outcome.map(|count| Reply::Count(u64::from(count))),
            Kind::Accept { listener, accepted } => outcome.and_then(|_| {
                let accepted = accepted.expect("an accept holds its socket");
                let context = self
                    .listeners
                    .get(&listener)
                    .ok_or_else(|| gone(listener))?;
                let parent = context.as_raw_socket() as SOCKET;
                // SAFETY: the option value is the listening socket, as the call documents.
                unsafe {
                    setsockopt(
                        accepted.as_raw_socket() as SOCKET,
                        SOL_SOCKET,
                        SO_UPDATE_ACCEPT_CONTEXT,
                        (&raw const parent).cast::<u8>(),
                        size_of::<SOCKET>() as i32,
                    )
                };
                let stream = TcpStream::from(accepted);
                let peer = stream.peer_addr()?;
                Ok(self.adopt(stream, peer))
            }),
            Kind::Connect {
                host,
                socket,
                remaining,
                deadline,
                expired,
            } => match outcome {
                Ok(_) => {
                    let socket = socket.expect("a connect holds its socket");
                    // SAFETY: the option takes no value, as the call documents.
                    unsafe {
                        setsockopt(
                            socket.as_raw_socket() as SOCKET,
                            SOL_SOCKET,
                            SO_UPDATE_CONNECT_CONTEXT,
                            null(),
                            0,
                        )
                    };
                    let stream = TcpStream::from(socket);
                    stream
                        .peer_addr()
                        .and_then(|peer| {
                            network::admit(&host, peer.ip())?;
                            stream.set_nodelay(true)?;
                            Ok(peer)
                        })
                        .map(|peer| self.adopt(stream, peer))
                }
                Err(_) if expired => Err(timed_out()),
                Err(error) if remaining.is_empty() => Err(error),
                Err(error) => {
                    match self.next_candidate(port, op, &host, remaining, deadline, Some(error)) {
                        Some(result) => result,
                        None => return,
                    }
                }
            },
        };
        done.push(Completion { op, result });
    }

    pub(super) fn finish(&mut self) {
        self.resolving.clear();
        for flight in self.flights.values_mut() {
            flight.op = None;
            flight.cancel();
        }
        self.sockets.clear();
        self.listeners.clear();
    }
}

impl Flight {
    fn new(op: OpId, socket: usize, kind: Kind, buffer: Vec<u8>) -> Box<Self> {
        Box::new(Self {
            // SAFETY: an OVERLAPPED of zeros is the documented initial state.
            overlapped: unsafe { zeroed() },
            op: Some(op),
            socket,
            kind,
            buffer,
        })
    }

    fn cancel(&self) {
        // SAFETY: the socket and the OVERLAPPED belong to a live operation; failure means it already completed.
        unsafe { CancelIoEx(self.socket as HANDLE, &raw const self.overlapped) };
    }
}
