use std::io;
use std::net::{SocketAddr, ToSocketAddrs};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

use crate::runtime::network;

/// What ends the host wait when a resolution has an answer.
pub(super) type Waker = Arc<dyn Fn() + Send + Sync>;

pub(super) type Resolved = io::Result<Vec<SocketAddr>>;

/// How long a connect may take, resolution included.
pub(super) const CONNECT_LIMIT: Duration = Duration::from_secs(30);

/// An abandoned lookup still holds its thread until the resolver answers, so the threads are counted.
const MAX_LOOKUPS: usize = 64;
static LOOKUPS: AtomicUsize = AtomicUsize::new(0);

pub(super) fn timed_out() -> io::Error {
    io::Error::new(io::ErrorKind::TimedOut, "the connect took too long")
}

/// Admits every candidate address before any is dialled.
pub(super) fn admit_all(host: &str, addresses: &[SocketAddr], private: bool) -> io::Result<()> {
    addresses
        .iter()
        .try_for_each(|address| network::admit(host, address.ip(), private))
}

/// getaddrinfo has no asynchronous form, so a name resolves on a short-lived thread and the waker ends the host wait; an address answers at once.
pub(super) fn resolve(host: &str, port: u16, wake: Waker) -> io::Result<Receiver<Resolved>> {
    let (sender, answer) = channel();
    if let Some(address) = network::literal(host) {
        let _ = sender.send(Ok(vec![SocketAddr::new(address, port)]));
        wake();
        return Ok(answer);
    }
    if LOOKUPS.fetch_add(1, Ordering::SeqCst) >= MAX_LOOKUPS {
        LOOKUPS.fetch_sub(1, Ordering::SeqCst);
        return Err(io::Error::new(
            io::ErrorKind::ResourceBusy,
            format!("{host}: {MAX_LOOKUPS} name lookups are already running"),
        ));
    }
    let host = host.to_string();
    std::thread::Builder::new()
        .name("wizzy-resolve".to_string())
        .spawn(move || {
            let found = (host.as_str(), port)
                .to_socket_addrs()
                .map(Iterator::collect::<Vec<_>>)
                .map_err(|error| {
                    io::Error::new(io::ErrorKind::NotFound, format!("{host}: {error}"))
                })
                .and_then(|addresses| {
                    if addresses.is_empty() {
                        Err(io::Error::new(
                            io::ErrorKind::NotFound,
                            format!("{host}: no address"),
                        ))
                    } else {
                        Ok(addresses)
                    }
                });
            LOOKUPS.fetch_sub(1, Ordering::SeqCst);
            let _ = sender.send(found);
            wake();
        })
        .inspect_err(|_| {
            LOOKUPS.fetch_sub(1, Ordering::SeqCst);
        })?;
    Ok(answer)
}
