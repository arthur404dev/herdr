use std::io;
use std::sync::{atomic::AtomicBool, Arc};

use tokio::sync::mpsc;
use tracing::{debug, error};

use crate::protocol::axis_link_v1::carrier::LocalEndpoint;
use crate::server::client_transport::{self, ServerEvent, SharedLinkRuntime};

pub(crate) fn accept_pending_client_connections(
    endpoint: &LocalEndpoint,
    next_client_id: &mut u64,
    runtime: &SharedLinkRuntime,
    should_quit: &Arc<AtomicBool>,
    server_event_tx: &mpsc::Sender<ServerEvent>,
) -> io::Result<()> {
    loop {
        match endpoint.accept() {
            Ok(connection) => {
                let client_id = *next_client_id;
                *next_client_id = next_client_id.saturating_add(1);
                let runtime = runtime.clone();
                let should_quit = should_quit.clone();
                let server_event_tx = server_event_tx.clone();
                std::thread::spawn(move || {
                    if let Err(error) = client_transport::handle_client_handshake(
                        connection,
                        client_id,
                        runtime,
                        &server_event_tx,
                        &should_quit,
                    ) {
                        debug!(client_id, %error, "Axis Link client handshake failed");
                    }
                });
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
