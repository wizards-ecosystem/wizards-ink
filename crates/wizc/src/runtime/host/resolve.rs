use std::io;
use std::net::{SocketAddr, ToSocketAddrs};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};

use crate::runtime::network;

/// What ends the host wait when a resolution has an answer.
pub(super) type Waker = Arc<dyn Fn() + Send + Sync>;

pub(super) type Resolved = io::Result<Vec<SocketAddr>>;

/// getaddrinfo has no asynchronous form, so a name resolves on a short-lived thread and the waker ends
/// the host wait; an address needs no lookup and answers at once.
pub(super) fn resolve(host: &str, port: u16, wake: Waker) -> io::Result<Receiver<Resolved>> {
    let (sender, answer) = channel();
    if let Some(address) = network::literal(host) {
        let _ = sender.send(Ok(vec![SocketAddr::new(address, port)]));
        wake();
        return Ok(answer);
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
            let _ = sender.send(found);
            wake();
        })?;
    Ok(answer)
}
