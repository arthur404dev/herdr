use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io::{self, BufRead as _, Read as _, Write as _};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::sync::{
    atomic::{AtomicBool, AtomicUsize, Ordering},
    Arc, Mutex,
};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use tokio::sync::mpsc;

use super::client_transport::ServerEvent;

const VERSION: u8 = 1;
const MAX_HANDSHAKE: usize = 512;
const MAX_STREAMS: usize = 64;
const MAX_LEASES: usize = 64;
const ACCEPT_POLL: Duration = Duration::from_millis(50);
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(2);
const ORPHAN_LEASE_TTL: Duration = Duration::from_secs(30);

type SharedLeases = Arc<Mutex<HashMap<String, (u64, Option<Instant>)>>>;

pub(crate) fn port_for_session(session: &str) -> u16 {
    let digest = Sha256::digest(session.as_bytes());
    40_000 + u16::from_be_bytes([digest[0], digest[1]]) % 5_000
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GatewayHandshake {
    version: u8,
    capability: String,
    probe: bool,
    pane_id: String,
    listener_id: String,
}

#[derive(Serialize)]
struct GatewayRequest<'a> {
    version: u8,
    capability: &'a str,
    probe: bool,
    pane_id: &'a str,
    listener_id: &'a str,
}

fn handshake(
    gateway: SocketAddr,
    capability: &str,
    probe: bool,
    pane_id: &str,
    listener_id: &str,
) -> io::Result<TcpStream> {
    let mut stream = TcpStream::connect_timeout(&gateway, HANDSHAKE_TIMEOUT)?;
    stream.set_read_timeout(Some(HANDSHAKE_TIMEOUT))?;
    stream.set_write_timeout(Some(HANDSHAKE_TIMEOUT))?;
    serde_json::to_writer(
        &mut stream,
        &GatewayRequest {
            version: VERSION,
            capability,
            probe,
            pane_id,
            listener_id,
        },
    )
    .map_err(io::Error::other)?;
    stream.write_all(b"\n")?;
    stream.flush()?;
    let mut status = [0_u8; 1];
    stream.read_exact(&mut status)?;
    if status != [0] {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "port-forward gateway rejected request",
        ));
    }
    stream.set_read_timeout(None)?;
    stream.set_write_timeout(None)?;
    Ok(stream)
}

pub(crate) fn probe(gateway: SocketAddr, capability: &str) -> io::Result<()> {
    handshake(gateway, capability, true, "", "").map(drop)
}

pub(crate) fn connect(
    gateway: SocketAddr,
    capability: &str,
    pane_id: &str,
    listener_id: &str,
) -> io::Result<TcpStream> {
    handshake(gateway, capability, false, pane_id, listener_id)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GatewayGrantError {
    Capacity,
}

pub(crate) struct TcpGateway {
    leases: SharedLeases,
    workers: Arc<GatewayWorkers>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl TcpGateway {
    pub(crate) fn start(session: &str, event_tx: mpsc::Sender<ServerEvent>) -> io::Result<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port_for_session(session)))?;
        listener.set_nonblocking(true)?;
        let leases = Arc::new(Mutex::new(HashMap::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let workers = Arc::new(GatewayWorkers::default());
        let thread_leases = Arc::clone(&leases);
        let thread_stop = Arc::clone(&stop);
        let thread_workers = Arc::clone(&workers);
        let thread = thread::spawn(move || {
            while !thread_stop.load(Ordering::Acquire) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        thread_workers.spawn(stream, Arc::clone(&thread_leases), event_tx.clone())
                    }
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                        thread::sleep(ACCEPT_POLL)
                    }
                    Err(_) => break,
                }
            }
        });
        Ok(Self {
            leases,
            workers,
            stop,
            thread: Some(thread),
        })
    }

    pub(crate) fn grant(
        &self,
        capability: String,
        client_id: u64,
    ) -> Result<(), GatewayGrantError> {
        let mut leases = self
            .leases
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        leases.retain(|_, (_, expires)| expires.is_none_or(|expires| expires > Instant::now()));
        if leases.len() >= MAX_LEASES {
            return Err(GatewayGrantError::Capacity);
        }
        leases.insert(
            capability,
            (client_id, Some(Instant::now() + ORPHAN_LEASE_TTL)),
        );
        Ok(())
    }

    pub(crate) fn activate_client(&self, client_id: u64) -> bool {
        let now = Instant::now();
        let mut activated = false;
        for (owner, expires) in self
            .leases
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .values_mut()
        {
            if *owner == client_id && expires.is_none_or(|expires| expires > now) {
                *expires = None;
                activated = true;
            }
        }
        activated
    }

    pub(crate) fn revoke_client(&self, client_id: u64) {
        self.leases
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .retain(|_, (owner, _)| *owner != client_id);
        self.workers.stop_client(client_id);
    }
}

impl Drop for TcpGateway {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        self.workers.stop_all();
    }
}

#[derive(Default)]
struct GatewayWorkers {
    stopping: AtomicBool,
    active: Arc<AtomicUsize>,
    workers: Mutex<Vec<GatewayWorker>>,
}

struct GatewayWorker {
    owner: Arc<std::sync::atomic::AtomicU64>,
    cancelled: Arc<AtomicBool>,
    incoming: TcpStream,
    outgoing: Arc<Mutex<Option<TcpStream>>>,
    thread: JoinHandle<()>,
}

impl GatewayWorkers {
    fn spawn(&self, stream: TcpStream, leases: SharedLeases, event_tx: mpsc::Sender<ServerEvent>) {
        if self
            .active
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |value| {
                (value < MAX_STREAMS).then_some(value + 1)
            })
            .is_err()
        {
            return;
        }
        let socket = match stream.try_clone() {
            Ok(socket) => socket,
            Err(_) => {
                self.active.fetch_sub(1, Ordering::AcqRel);
                return;
            }
        };
        let mut workers = self
            .workers
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        reap_finished(&mut workers);
        if self.stopping.load(Ordering::Acquire) {
            self.active.fetch_sub(1, Ordering::AcqRel);
            return;
        }
        let owner = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let cancelled = Arc::new(AtomicBool::new(false));
        let outgoing = Arc::new(Mutex::new(None));
        let thread_owner = Arc::clone(&owner);
        let thread_cancelled = Arc::clone(&cancelled);
        let thread_outgoing = Arc::clone(&outgoing);
        let active = Arc::clone(&self.active);
        let thread = thread::spawn(move || {
            let _guard = ActiveStream(active);
            let _ = serve(
                stream,
                &leases,
                &event_tx,
                &thread_owner,
                &thread_cancelled,
                &thread_outgoing,
            );
        });
        workers.push(GatewayWorker {
            owner,
            cancelled,
            incoming: socket,
            outgoing,
            thread,
        });
    }

    fn stop_client(&self, client_id: u64) {
        let mut workers = self
            .workers
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        for worker in workers
            .iter()
            .filter(|worker| worker.owner.load(Ordering::Acquire) == client_id)
        {
            worker.cancelled.store(true, Ordering::Release);
            shutdown_worker(worker);
        }
        join_matching(&mut workers, |worker| {
            worker.owner.load(Ordering::Acquire) == client_id
        });
    }

    fn stop_all(&self) {
        self.stopping.store(true, Ordering::Release);
        let mut workers = self
            .workers
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        for worker in workers.iter() {
            worker.cancelled.store(true, Ordering::Release);
            shutdown_worker(worker);
        }
        for worker in workers.drain(..) {
            let _ = worker.thread.join();
        }
    }
}

struct ActiveStream(Arc<AtomicUsize>);
impl Drop for ActiveStream {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

fn shutdown_worker(worker: &GatewayWorker) {
    let _ = worker.incoming.shutdown(std::net::Shutdown::Both);
    if let Some(outgoing) = worker
        .outgoing
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .as_ref()
    {
        let _ = outgoing.shutdown(std::net::Shutdown::Both);
    }
}

fn reap_finished(workers: &mut Vec<GatewayWorker>) {
    join_matching(workers, |worker| worker.thread.is_finished());
}

fn join_matching(
    workers: &mut Vec<GatewayWorker>,
    mut matches: impl FnMut(&GatewayWorker) -> bool,
) {
    let mut index = 0;
    while index < workers.len() {
        if matches(&workers[index]) {
            let worker = workers.swap_remove(index);
            let _ = worker.thread.join();
        } else {
            index += 1;
        }
    }
}

fn serve(
    mut incoming: TcpStream,
    leases: &Mutex<HashMap<String, (u64, Option<Instant>)>>,
    event_tx: &mpsc::Sender<ServerEvent>,
    owner_slot: &std::sync::atomic::AtomicU64,
    cancelled: &AtomicBool,
    outgoing_slot: &Mutex<Option<TcpStream>>,
) -> io::Result<()> {
    incoming.set_read_timeout(Some(HANDSHAKE_TIMEOUT))?;
    incoming.set_write_timeout(Some(HANDSHAKE_TIMEOUT))?;
    let mut line = Vec::new();
    std::io::BufReader::new(incoming.try_clone()?)
        .take((MAX_HANDSHAKE + 1) as u64)
        .read_until(b'\n', &mut line)?;
    if line.len() > MAX_HANDSHAKE || !line.ends_with(b"\n") {
        return reject(&mut incoming);
    }
    let request = match serde_json::from_slice::<GatewayHandshake>(&line) {
        Ok(request)
            if request.version == VERSION
                && request.capability.len() == 64
                && ((request.probe
                    && request.pane_id.is_empty()
                    && request.listener_id.is_empty())
                    || (!request.probe
                        && request.pane_id.len() <= 128
                        && request.listener_id.len() == 66
                        && request.listener_id.starts_with("l_"))) =>
        {
            request
        }
        _ => return reject(&mut incoming),
    };
    let owner = {
        let mut leases = leases.lock().unwrap_or_else(|error| error.into_inner());
        leases.retain(|_, (_, expires)| expires.is_none_or(|expires| expires > Instant::now()));
        let mut matched = None;
        for capability in leases.keys() {
            if constant_time_eq(capability.as_bytes(), request.capability.as_bytes()) {
                matched = Some(capability.clone());
            }
        }
        let owner = matched.and_then(|capability| {
            leases.get_mut(&capability).map(|(owner, expires)| {
                if expires.is_some() {
                    *expires = Some(Instant::now() + ORPHAN_LEASE_TTL);
                }
                *owner
            })
        });
        if let Some(owner) = owner {
            owner_slot.store(owner, Ordering::Release);
        }
        owner
    };
    if owner.is_none() {
        return reject(&mut incoming);
    }
    if request.probe {
        incoming.write_all(&[0])?;
        incoming.flush()?;
        return Ok(());
    }

    let (reply_tx, reply_rx) = std::sync::mpsc::sync_channel(1);
    if event_tx
        .try_send(ServerEvent::GatewayResolve {
            pane_id: request.pane_id,
            listener_id: request.listener_id,
            reply: reply_tx,
        })
        .is_err()
    {
        reject(&mut incoming)?;
        return Err(io::Error::new(
            io::ErrorKind::WouldBlock,
            "gateway resolve queue unavailable",
        ));
    }
    let endpoint = match reply_rx.recv_timeout(HANDSHAKE_TIMEOUT) {
        Ok(Ok(endpoint)) => endpoint,
        Ok(Err(())) => {
            reject(&mut incoming)?;
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "listener unavailable",
            ));
        }
        Err(_) => {
            reject(&mut incoming)?;
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "gateway resolve timed out",
            ));
        }
    };
    let mut outgoing = match TcpStream::connect_timeout(&endpoint, HANDSHAKE_TIMEOUT) {
        Ok(outgoing) => outgoing,
        Err(error) => {
            reject(&mut incoming)?;
            return Err(error);
        }
    };
    if let Ok(clone) = outgoing.try_clone() {
        *outgoing_slot
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = Some(clone);
    }
    if cancelled.load(Ordering::Acquire) {
        let _ = outgoing.shutdown(std::net::Shutdown::Both);
        return Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "gateway attachment revoked",
        ));
    }
    incoming.write_all(&[0])?;
    incoming.flush()?;
    incoming.set_read_timeout(None)?;
    incoming.set_write_timeout(None)?;
    relay(incoming, &mut outgoing)
}

fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    if left.len() != 64 || right.len() != 64 {
        return false;
    }
    left.iter()
        .zip(right)
        .fold(0_u8, |difference, (left, right)| {
            difference | (left ^ right)
        })
        == 0
}

fn reject(stream: &mut TcpStream) -> io::Result<()> {
    stream.write_all(&[1])
}

fn relay(incoming: TcpStream, outgoing: &mut TcpStream) -> io::Result<()> {
    let mut upload_in = incoming.try_clone()?;
    let mut upload_out = outgoing.try_clone()?;
    let mut download_in = outgoing.try_clone()?;
    let mut download_out = incoming;
    let upload = thread::spawn(move || {
        let result = io::copy(&mut upload_in, &mut upload_out);
        let _ = upload_out.shutdown(std::net::Shutdown::Write);
        result
    });
    let download = io::copy(&mut download_in, &mut download_out);
    let _ = download_out.shutdown(std::net::Shutdown::Write);
    let upload = upload
        .join()
        .unwrap_or_else(|_| Err(io::Error::other("relay panicked")));
    upload.and(download).map(|_| ())
}

pub(crate) fn endpoint(address: IpAddr, port: u16) -> SocketAddr {
    SocketAddr::new(address, port)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gateway() -> (TcpGateway, SocketAddr, mpsc::Receiver<ServerEvent>) {
        let (tx, rx) = mpsc::channel(8);
        for attempt in 0..1000 {
            let session = format!("gateway-test-{}-{attempt}", std::process::id());
            if let Ok(gateway) = TcpGateway::start(&session, tx.clone()) {
                return (
                    gateway,
                    SocketAddr::from((Ipv4Addr::LOCALHOST, port_for_session(&session))),
                    rx,
                );
            }
        }
        panic!("no gateway test port available")
    }

    #[test]
    fn malformed_expired_and_revoked_capabilities_are_rejected() {
        let (gateway, address, _events) = gateway();
        let mut malformed = TcpStream::connect(address).unwrap();
        malformed.write_all(b"{}\n").unwrap();
        let mut status = [0];
        malformed.read_exact(&mut status).unwrap();
        assert_eq!(status, [1]);

        let capability = "a".repeat(64);
        gateway.grant(capability.clone(), 7).unwrap();
        let previous_expiry = Instant::now() + Duration::from_secs(1);
        gateway
            .leases
            .lock()
            .unwrap()
            .get_mut(&capability)
            .unwrap()
            .1 = Some(previous_expiry);
        probe(address, &capability).unwrap();
        assert!(gateway.leases.lock().unwrap()[&capability]
            .1
            .is_some_and(|expires| expires > previous_expiry));
        assert!(probe(address, &"f".repeat(64)).is_err());

        gateway
            .leases
            .lock()
            .unwrap()
            .get_mut(&capability)
            .unwrap()
            .1 = Some(Instant::now() - Duration::from_secs(1));
        assert!(probe(address, &capability).is_err());
        assert!(connect(
            address,
            &capability,
            "p_1",
            &format!("l_{}", "b".repeat(64))
        )
        .is_err());

        gateway.grant(capability.clone(), 7).unwrap();
        gateway.revoke_client(7);
        assert!(connect(
            address,
            &capability,
            "p_1",
            &format!("l_{}", "b".repeat(64))
        )
        .is_err());
    }

    #[test]
    fn activated_lease_has_no_attachment_lifetime_expiry() {
        let (gateway, address, _) = gateway();
        let capability = "9".repeat(64);
        gateway.grant(capability.clone(), 19).unwrap();
        assert!(gateway.activate_client(19));
        assert_eq!(gateway.leases.lock().unwrap()[&capability].1, None);
        probe(address, &capability).unwrap();
        assert_eq!(gateway.leases.lock().unwrap()[&capability].1, None);
    }

    #[test]
    fn lease_capacity_refuses_the_sixty_fifth_grant() {
        let (gateway, _, _) = gateway();
        for value in 0..MAX_LEASES {
            gateway
                .grant(format!("{value:064x}"), value as u64)
                .unwrap();
        }
        assert_eq!(gateway.leases.lock().unwrap().len(), MAX_LEASES);
        assert_eq!(
            gateway.grant("f".repeat(64), 99),
            Err(GatewayGrantError::Capacity)
        );
    }

    #[test]
    fn timing_safe_capability_comparison_checks_fixed_length() {
        assert!(constant_time_eq(&[7; 64], &[7; 64]));
        assert!(!constant_time_eq(&[7; 64], &[8; 64]));
        assert!(!constant_time_eq(&[7; 63], &[7; 63]));
    }

    #[test]
    fn full_resolve_queue_rejects_without_blocking_the_gateway_worker() {
        let (tx, _rx) = mpsc::channel(1);
        let (reply, _) = std::sync::mpsc::sync_channel(1);
        tx.try_send(ServerEvent::GatewayResolve {
            pane_id: "occupied".into(),
            listener_id: format!("l_{}", "a".repeat(64)),
            reply,
        })
        .unwrap();
        let mut started = None;
        for attempt in 0..1000 {
            let session = format!("gateway-full-test-{}-{attempt}", std::process::id());
            if let Ok(gateway) = TcpGateway::start(&session, tx.clone()) {
                started = Some((
                    gateway,
                    SocketAddr::from((Ipv4Addr::LOCALHOST, port_for_session(&session))),
                ));
                break;
            }
        }
        let (gateway, address) = started.expect("gateway port");
        let capability = "e".repeat(64);
        gateway.grant(capability.clone(), 11).unwrap();
        let before = Instant::now();
        assert!(connect(
            address,
            &capability,
            "p_1",
            &format!("l_{}", "f".repeat(64))
        )
        .is_err());
        assert!(before.elapsed() < HANDSHAKE_TIMEOUT);
    }

    #[test]
    fn revoking_attachment_shuts_down_and_joins_its_active_relay() {
        let (gateway, address, mut events) = gateway();
        let capability = "1".repeat(64);
        let listener_id = format!("l_{}", "2".repeat(64));
        gateway.grant(capability.clone(), 12).unwrap();
        let target = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let target_address = target.local_addr().unwrap();
        let (received_tx, received_rx) = std::sync::mpsc::sync_channel(1);
        let target_worker = thread::spawn(move || {
            let (mut stream, _) = target.accept().unwrap();
            let mut bytes = [0; 6];
            stream.read_exact(&mut bytes).unwrap();
            received_tx.send(()).unwrap();
            let mut rest = Vec::new();
            stream.read_to_end(&mut rest).unwrap();
            bytes
        });
        let (client_tx, client_rx) = std::sync::mpsc::sync_channel(1);
        thread::spawn(move || {
            client_tx
                .send(connect(address, &capability, "p_1", &listener_id))
                .unwrap();
        });
        let ServerEvent::GatewayResolve { reply, .. } = events.blocking_recv().unwrap() else {
            panic!("expected resolve");
        };
        reply.send(Ok(target_address)).unwrap();
        let mut client = client_rx.recv().unwrap().unwrap();
        client.write_all(b"active").unwrap();
        received_rx.recv_timeout(HANDSHAKE_TIMEOUT).unwrap();
        gateway.revoke_client(12);
        let mut byte = [0];
        assert!(matches!(client.read(&mut byte), Ok(0) | Err(_)));
        assert_eq!(target_worker.join().unwrap(), *b"active");
        assert!(gateway
            .workers
            .workers
            .lock()
            .unwrap()
            .iter()
            .all(|worker| worker.owner.load(Ordering::Acquire) != 12));
    }

    #[test]
    fn valid_gateway_request_relays_only_the_resolved_endpoint() {
        let (gateway, address, mut events) = gateway();
        let capability = "c".repeat(64);
        let listener_id = format!("l_{}", "d".repeat(64));
        gateway.grant(capability.clone(), 9).unwrap();

        let target = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let target_address = target.local_addr().unwrap();
        let echo = thread::spawn(move || {
            let (mut stream, _) = target.accept().unwrap();
            let mut bytes = [0_u8; 4];
            stream.read_exact(&mut bytes).unwrap();
            stream.write_all(&bytes).unwrap();
        });
        let expected_id = listener_id.clone();
        let worker = thread::spawn(move || {
            let mut stream = connect(address, &capability, "p_1", &listener_id).unwrap();
            stream.write_all(b"ping").unwrap();
            let mut bytes = [0_u8; 4];
            stream.read_exact(&mut bytes).unwrap();
            bytes
        });
        match events.blocking_recv().unwrap() {
            ServerEvent::GatewayResolve {
                pane_id,
                listener_id: resolved_id,
                reply,
            } => {
                assert_eq!(pane_id, "p_1");
                assert_eq!(resolved_id, expected_id);
                reply.send(Ok(target_address)).unwrap();
            }
            event => panic!("unexpected event: {event:?}"),
        }
        assert_eq!(worker.join().unwrap(), *b"ping");
        echo.join().unwrap();
    }
}
