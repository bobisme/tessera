//! Addresses for programs that listen.
use std::{
    net::{SocketAddr, TcpListener},
    sync::{
        OnceLock,
        atomic::{AtomicU16, Ordering},
    },
};

/// An address for one run. The test holds a port of 127.0.0.1 to its end, so
/// another test has another port, and each run has a loopback address of its own
/// with this one. A port that is closed again would not do: the system can give
/// it to the next socket that asks for any port.
pub fn address() -> SocketAddr {
    static PORT: OnceLock<TcpListener> = OnceLock::new();
    static NEXT: AtomicU16 = AtomicU16::new(1);
    let held = PORT.get_or_init(|| TcpListener::bind("127.0.0.1:0").unwrap());
    let [high, low] = NEXT.fetch_add(1, Ordering::Relaxed).to_be_bytes();
    SocketAddr::from(([127, 64, high, low], held.local_addr().unwrap().port()))
}
