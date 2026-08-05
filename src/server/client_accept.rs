use std::io;
use std::sync::{
    atomic::{AtomicBool, AtomicUsize, Ordering},
    Arc,
};

use tokio::sync::mpsc;
use tracing::{debug, error, info};

use crate::protocol::axis_link_v1::carrier::LocalEndpoint;
use crate::server::client_transport::{self, ServerEvent, SharedLinkRuntime};

// Keep unauthenticated handshakes aligned with the runtime attachment limit.
const MAX_HANDSHAKES_IN_FLIGHT: usize = 32;
const _: () = assert!(MAX_HANDSHAKES_IN_FLIGHT == crate::protocol::axis_link_v1::core::MAX_CLIENTS);

pub(crate) struct HandshakePermit(Arc<AtomicUsize>);

impl HandshakePermit {
    pub(crate) fn try_acquire(in_flight: Arc<AtomicUsize>) -> Option<Self> {
        in_flight
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |count| {
                (count < MAX_HANDSHAKES_IN_FLIGHT).then_some(count + 1)
            })
            .ok()
            .map(|_| Self(in_flight))
    }
}

impl Drop for HandshakePermit {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Release);
    }
}

pub(crate) fn accept_pending_client_connections(
    endpoint: &LocalEndpoint,
    next_client_id: &mut u64,
    runtime: &SharedLinkRuntime,
    should_quit: &Arc<AtomicBool>,
    server_event_tx: &mpsc::Sender<ServerEvent>,
    handshakes_in_flight: &Arc<AtomicUsize>,
) -> io::Result<()> {
    loop {
        match endpoint.accept() {
            Ok(connection) => {
                let Some(permit) = HandshakePermit::try_acquire(handshakes_in_flight.clone())
                else {
                    debug!("Axis Link handshake admission limit reached");
                    continue;
                };
                let client_id = *next_client_id;
                *next_client_id = next_client_id.saturating_add(1);
                info!(client_id, "Axis Link carrier accepted");
                let runtime = runtime.clone();
                let should_quit = should_quit.clone();
                let server_event_tx = server_event_tx.clone();
                if let Err(error) = std::thread::Builder::new().spawn(move || {
                    if let Err(error) = client_transport::handle_client_handshake_with_admission(
                        connection,
                        client_id,
                        runtime,
                        &server_event_tx,
                        &should_quit,
                        Some(permit),
                    ) {
                        info!(client_id, error_kind = ?error.kind(), "Axis Link handshake failed");
                    }
                }) {
                    error!(%error, "Axis Link handshake thread spawn failed");
                }
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
            Err(error) => {
                error!(%error, "Axis Link listener accept failed");
                break;
            }
        }
    }
    Ok(())
}

#[cfg(unix)]
pub(crate) fn reject_pending_client_connections(endpoint: &LocalEndpoint) -> io::Result<()> {
    loop {
        match endpoint.accept() {
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
            Err(error) => {
                error!(%error, "Axis Link listener reject failed");
                break;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handshake_admission_is_bounded_and_recovers() {
        let in_flight = Arc::new(AtomicUsize::new(0));
        let permits = (0..MAX_HANDSHAKES_IN_FLIGHT)
            .map(|_| HandshakePermit::try_acquire(in_flight.clone()).expect("admitted"))
            .collect::<Vec<_>>();
        assert!(HandshakePermit::try_acquire(in_flight.clone()).is_none());
        drop(permits);
        assert!(HandshakePermit::try_acquire(in_flight).is_some());
    }
}
