use crate::api::schema::PaneTcpListenerSnapshot;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io;
use std::net::{Ipv4Addr, Ipv6Addr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::{
    atomic::{AtomicBool, AtomicUsize, Ordering},
    Arc, Mutex,
};
use std::thread::{self, JoinHandle};
use std::time::Duration;

const MAX_PORTS: usize = 128;
const MAX_STREAMS: usize = 64;
const ACCEPT_POLL: Duration = Duration::from_millis(50);

type Target = (String, String);

pub(crate) struct PortForwardRuntime {
    gateway: SocketAddr,
    capability: Arc<str>,
    generations: HashMap<String, u64>,
    panes: HashMap<String, Vec<(u16, String)>>,
    ports: BTreeMap<u16, BoundPort>,
    active_streams: Arc<AtomicUsize>,
    relays: Arc<RelayWorkers>,
}

impl PortForwardRuntime {
    pub(crate) fn new(gateway: SocketAddr, capability: String) -> Self {
        Self {
            gateway,
            capability: capability.into(),
            generations: HashMap::new(),
            panes: HashMap::new(),
            ports: BTreeMap::new(),
            active_streams: Arc::new(AtomicUsize::new(0)),
            relays: Arc::new(RelayWorkers::default()),
        }
    }

    pub(crate) fn forwards_pane_port(&self, pane_id: &str, port: u16) -> bool {
        self.ports
            .get(&port)
            .is_some_and(|bound| bound.target.0 == pane_id)
    }

    /// Reconciles one complete projected pane inventory. Omitted pane IDs are tombstones.
    pub(crate) fn reconcile(&mut self, snapshots: Vec<PaneTcpListenerSnapshot>) {
        if crate::server::tcp_gateway::probe(self.gateway, &self.capability).is_err() {
            self.ports.clear();
            return;
        }
        let inventory = snapshots
            .iter()
            .map(|snapshot| snapshot.pane_id.as_str())
            .collect::<HashSet<_>>();
        self.panes
            .retain(|pane, _| inventory.contains(pane.as_str()));
        self.generations
            .retain(|pane, _| inventory.contains(pane.as_str()));

        for snapshot in snapshots {
            if !snapshot.supported || !snapshot.complete || !snapshot.authoritative {
                continue;
            }
            if self
                .generations
                .get(&snapshot.pane_id)
                .is_some_and(|generation| snapshot.generation <= *generation)
            {
                continue;
            }
            self.generations
                .insert(snapshot.pane_id.clone(), snapshot.generation);
            self.panes.insert(
                snapshot.pane_id,
                snapshot
                    .listeners
                    .into_iter()
                    .take(MAX_PORTS)
                    .map(|listener| (listener.port, listener.id))
                    .collect(),
            );
        }

        let mut candidates = BTreeMap::<u16, Vec<Target>>::new();
        for (pane, listeners) in &self.panes {
            for (port, listener) in listeners {
                candidates
                    .entry(*port)
                    .or_default()
                    .push((pane.clone(), listener.clone()));
            }
        }
        for targets in candidates.values_mut() {
            targets.sort();
            targets.dedup();
        }
        candidates.retain(|_, targets| targets.len() == 1);
        while candidates.len() > MAX_PORTS {
            candidates.pop_last();
        }

        self.ports.retain(|port, bound| {
            candidates
                .get(port)
                .is_some_and(|targets| targets[0] == bound.target)
        });
        for (port, targets) in candidates {
            if self.ports.contains_key(&port) {
                continue;
            }
            let target = targets.into_iter().next().expect("sole target");
            match BoundPort::bind(
                port,
                target,
                self.gateway,
                Arc::clone(&self.capability),
                Arc::clone(&self.active_streams),
                Arc::clone(&self.relays),
            ) {
                Ok(bound) => {
                    self.ports.insert(port, bound);
                }
                Err(error) => {
                    tracing::warn!(port, %error, "automatic port forwarding skipped local port");
                }
            }
        }
    }
}

impl Drop for PortForwardRuntime {
    fn drop(&mut self) {
        self.ports.clear();
        self.relays.stop_and_join();
    }
}

struct BoundPort {
    target: Target,
    stop: Arc<AtomicBool>,
    threads: Vec<JoinHandle<()>>,
}

impl BoundPort {
    fn bind(
        port: u16,
        target: Target,
        gateway: SocketAddr,
        capability: Arc<str>,
        active_streams: Arc<AtomicUsize>,
        relays: Arc<RelayWorkers>,
    ) -> io::Result<Self> {
        let ipv4 = TcpListener::bind((Ipv4Addr::LOCALHOST, port))?;
        let ipv6 = match TcpListener::bind((Ipv6Addr::LOCALHOST, port)) {
            Ok(listener) => listener,
            Err(error) => {
                drop(ipv4);
                return Err(error);
            }
        };
        ipv4.set_nonblocking(true)?;
        ipv6.set_nonblocking(true)?;
        let stop = Arc::new(AtomicBool::new(false));
        let threads = [ipv4, ipv6]
            .into_iter()
            .map(|listener| {
                let target = target.clone();
                let stop = Arc::clone(&stop);
                let capability = Arc::clone(&capability);
                let active_streams = Arc::clone(&active_streams);
                let relays = Arc::clone(&relays);
                thread::spawn(move || {
                    while !stop.load(Ordering::Acquire) {
                        match listener.accept() {
                            Ok((local, _)) => {
                                if active_streams
                                    .fetch_update(Ordering::AcqRel, Ordering::Acquire, |value| {
                                        (value < MAX_STREAMS).then_some(value + 1)
                                    })
                                    .is_err()
                                {
                                    continue;
                                }
                                relays.spawn(
                                    local,
                                    gateway,
                                    Arc::clone(&capability),
                                    target.clone(),
                                    Arc::clone(&active_streams),
                                );
                            }
                            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                                thread::sleep(ACCEPT_POLL)
                            }
                            Err(_) => break,
                        }
                    }
                })
            })
            .collect();
        Ok(Self {
            target,
            stop,
            threads,
        })
    }
}

impl Drop for BoundPort {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        for thread in self.threads.drain(..) {
            let _ = thread.join();
        }
    }
}

#[derive(Default)]
struct RelayWorkers {
    stopping: Arc<AtomicBool>,
    workers: Mutex<Vec<RelayWorker>>,
}

struct RelayWorker {
    local: TcpStream,
    remote: Arc<Mutex<Option<TcpStream>>>,
    thread: JoinHandle<()>,
}

impl RelayWorkers {
    fn spawn(
        &self,
        local: TcpStream,
        gateway: SocketAddr,
        capability: Arc<str>,
        target: Target,
        active_streams: Arc<AtomicUsize>,
    ) {
        let socket = match local.try_clone() {
            Ok(socket) => socket,
            Err(_) => {
                active_streams.fetch_sub(1, Ordering::AcqRel);
                return;
            }
        };
        let mut workers = self
            .workers
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        reap_finished(&mut workers);
        if self.stopping.load(Ordering::Acquire) {
            active_streams.fetch_sub(1, Ordering::AcqRel);
            let _ = local.shutdown(Shutdown::Both);
            return;
        }
        let remote_slot = Arc::new(Mutex::new(None));
        let thread_remote = Arc::clone(&remote_slot);
        let stopping = Arc::clone(&self.stopping);
        let thread = thread::spawn(move || {
            let _guard = ActiveStream(active_streams);
            if let Ok(remote) =
                crate::server::tcp_gateway::connect(gateway, &capability, &target.0, &target.1)
            {
                if let Ok(clone) = remote.try_clone() {
                    *thread_remote
                        .lock()
                        .unwrap_or_else(|error| error.into_inner()) = Some(clone);
                }
                if stopping.load(Ordering::Acquire) {
                    let _ = remote.shutdown(Shutdown::Both);
                    return;
                }
                let _ = relay(local, remote);
            }
        });
        workers.push(RelayWorker {
            local: socket,
            remote: remote_slot,
            thread,
        });
    }

    fn stop_and_join(&self) {
        self.stopping.store(true, Ordering::Release);
        let mut workers = self
            .workers
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        for worker in workers.iter() {
            let _ = worker.local.shutdown(Shutdown::Both);
            if let Some(remote) = worker
                .remote
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .as_ref()
            {
                let _ = remote.shutdown(Shutdown::Both);
            }
        }
        for worker in workers.drain(..) {
            let _ = worker.thread.join();
        }
    }
}

fn reap_finished(workers: &mut Vec<RelayWorker>) {
    let mut index = 0;
    while index < workers.len() {
        if workers[index].thread.is_finished() {
            let worker = workers.swap_remove(index);
            let _ = worker.thread.join();
        } else {
            index += 1;
        }
    }
}

struct ActiveStream(Arc<AtomicUsize>);
impl Drop for ActiveStream {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

fn relay(local: TcpStream, remote: TcpStream) -> io::Result<()> {
    let mut upload_in = local.try_clone()?;
    let mut upload_out = remote.try_clone()?;
    let mut download_in = remote;
    let mut download_out = local;
    let upload = thread::spawn(move || {
        let result = io::copy(&mut upload_in, &mut upload_out);
        let _ = upload_out.shutdown(Shutdown::Write);
        result
    });
    let download = io::copy(&mut download_in, &mut download_out);
    let _ = download_out.shutdown(Shutdown::Write);
    let upload = upload
        .join()
        .unwrap_or_else(|_| Err(io::Error::other("relay panicked")));
    upload.and(download).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::schema::{PaneTcpListener, TcpListenerBind, TcpListenerFamily};
    use std::io::{BufRead as _, Read as _, Write as _};

    fn authenticated_gateway() -> (crate::server::tcp_gateway::TcpGateway, SocketAddr, String) {
        let (events, _) = tokio::sync::mpsc::channel(8);
        for attempt in 0..1000 {
            let session = format!("port-forward-health-{}-{attempt}", std::process::id());
            if let Ok(gateway) =
                crate::server::tcp_gateway::TcpGateway::start(&session, events.clone())
            {
                let capability = format!("{attempt:064x}");
                gateway.grant(capability.clone(), attempt).unwrap();
                let address = SocketAddr::from((
                    Ipv4Addr::LOCALHOST,
                    crate::server::tcp_gateway::port_for_session(&session),
                ));
                return (gateway, address, capability);
            }
        }
        panic!("no gateway test port available")
    }

    fn free_dual_stack_port() -> u16 {
        for _ in 0..100 {
            let ipv4 = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
            let port = ipv4.local_addr().unwrap().port();
            if let Ok(ipv6) = TcpListener::bind((Ipv6Addr::LOCALHOST, port)) {
                drop(ipv6);
                drop(ipv4);
                return port;
            }
        }
        panic!("no dual-stack loopback port available")
    }

    fn pane_snapshot(
        pane: &str,
        port: u16,
        generation: u64,
        listeners: bool,
    ) -> PaneTcpListenerSnapshot {
        PaneTcpListenerSnapshot {
            pane_id: pane.into(),
            generation,
            supported: true,
            complete: true,
            authoritative: true,
            listeners: listeners
                .then(|| PaneTcpListener {
                    id: format!(
                        "l_{}",
                        (pane.as_bytes().first().copied().unwrap_or(b'a') as char)
                            .to_string()
                            .repeat(64)
                    ),
                    port,
                    family: TcpListenerFamily::Ipv4,
                    bind: TcpListenerBind::Wildcard,
                    pid: 1,
                })
                .into_iter()
                .collect(),
        }
    }

    fn snapshot(port: u16, generation: u64, listeners: bool) -> PaneTcpListenerSnapshot {
        pane_snapshot("p_1", port, generation, listeners)
    }

    #[test]
    fn authoritative_inventory_binds_both_loopbacks_and_releases_removed_pane() {
        let port = free_dual_stack_port();
        let (_gateway, address, capability) = authenticated_gateway();
        let mut runtime = PortForwardRuntime::new(address, capability);
        runtime.reconcile(vec![snapshot(port, 1, true)]);
        assert!(runtime.forwards_pane_port("p_1", port));
        assert!(!runtime.forwards_pane_port("p_2", port));
        assert!(TcpStream::connect((Ipv4Addr::LOCALHOST, port)).is_ok());
        assert!(TcpStream::connect((Ipv6Addr::LOCALHOST, port)).is_ok());

        runtime.reconcile(vec![PaneTcpListenerSnapshot {
            complete: false,
            authoritative: false,
            ..snapshot(port, 2, false)
        }]);
        assert!(TcpStream::connect((Ipv4Addr::LOCALHOST, port)).is_ok());
        runtime.reconcile(Vec::new());
        assert!(!runtime.forwards_pane_port("p_1", port));
        assert!(TcpStream::connect((Ipv4Addr::LOCALHOST, port)).is_err());
        assert!(TcpListener::bind((Ipv4Addr::LOCALHOST, port)).is_ok());
        assert!(TcpListener::bind((Ipv6Addr::LOCALHOST, port)).is_ok());
    }

    #[test]
    fn duplicate_port_is_deterministically_unbound_until_one_target_remains() {
        let port = free_dual_stack_port();
        let (_gateway, address, capability) = authenticated_gateway();
        let mut runtime = PortForwardRuntime::new(address, capability);
        let first = pane_snapshot("a", port, 1, true);
        let second = pane_snapshot("b", port, 1, true);
        runtime.reconcile(vec![second.clone(), first.clone()]);
        assert!(!runtime.ports.contains_key(&port));
        runtime.reconcile(vec![first.clone(), second]);
        assert!(!runtime.ports.contains_key(&port));
        runtime.reconcile(vec![first]);
        assert_eq!(
            runtime.ports.get(&port).map(|bound| &bound.target.0),
            Some(&"a".into())
        );
    }

    #[test]
    fn projected_listener_reaches_fresh_gateway_resolve_and_echo_then_unbinds() {
        use crate::server::client_transport::ServerEvent;
        use crate::server::tcp_gateway::{port_for_session, TcpGateway};
        use tokio::sync::mpsc;

        let (events_tx, mut events_rx) = mpsc::channel(8);
        let mut started = None;
        for attempt in 0..1000 {
            let session = format!("port-forward-path-{}-{attempt}", std::process::id());
            if let Ok(gateway) = TcpGateway::start(&session, events_tx.clone()) {
                started = Some((
                    gateway,
                    SocketAddr::from((Ipv4Addr::LOCALHOST, port_for_session(&session))),
                ));
                break;
            }
        }
        let (gateway, gateway_address) = started.expect("gateway port");
        let capability = "3".repeat(64);
        gateway.grant(capability.clone(), 13).unwrap();
        let target = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let target_address = target.local_addr().unwrap();
        let echo = thread::spawn(move || {
            let (mut stream, _) = target.accept().unwrap();
            let mut bytes = [0; 4];
            stream.read_exact(&mut bytes).unwrap();
            stream.write_all(&bytes).unwrap();
        });
        let resolver = thread::spawn(move || {
            let ServerEvent::GatewayResolve {
                pane_id,
                listener_id,
                reply,
            } = events_rx.blocking_recv().unwrap()
            else {
                panic!("expected resolve");
            };
            assert_eq!(pane_id, "p_1");
            assert!(listener_id.starts_with("l_"));
            reply.send(Ok(target_address)).unwrap();
        });

        let local_port = free_dual_stack_port();
        let mut runtime = PortForwardRuntime::new(gateway_address, capability);
        runtime.reconcile(vec![snapshot(local_port, 1, true)]);
        let mut local = TcpStream::connect((Ipv4Addr::LOCALHOST, local_port)).unwrap();
        local
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        local.write_all(b"ping").unwrap();
        let mut bytes = [0; 4];
        local.read_exact(&mut bytes).unwrap();
        assert_eq!(&bytes, b"ping");
        resolver.join().unwrap();
        echo.join().unwrap();

        runtime.reconcile(Vec::new());
        assert!(TcpListener::bind((Ipv4Addr::LOCALHOST, local_port)).is_ok());
        assert!(TcpListener::bind((Ipv6Addr::LOCALHOST, local_port)).is_ok());
    }

    #[test]
    fn dropping_attachment_runtime_joins_active_local_relay() {
        let port = free_dual_stack_port();
        let gateway = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let gateway_address = gateway.local_addr().unwrap();
        let (ready_tx, ready_rx) = std::sync::mpsc::sync_channel(1);
        let gateway_worker = thread::spawn(move || {
            for probe in [true, false] {
                let (mut stream, _) = gateway.accept().unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                let mut line = Vec::new();
                std::io::BufReader::new(stream.try_clone().unwrap())
                    .read_until(b'\n', &mut line)
                    .unwrap();
                stream.write_all(&[0]).unwrap();
                if !probe {
                    ready_tx.send(()).unwrap();
                    let mut bytes = Vec::new();
                    let _ = stream.read_to_end(&mut bytes);
                }
            }
        });
        let mut runtime = PortForwardRuntime::new(gateway_address, "4".repeat(64));
        runtime.reconcile(vec![snapshot(port, 1, true)]);
        let mut local = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        ready_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        drop(runtime);
        let mut byte = [0];
        assert!(matches!(local.read(&mut byte), Ok(0) | Err(_)));
        gateway_worker.join().unwrap();
    }

    #[test]
    fn unauthenticated_listener_never_binds_projected_ports() {
        let gateway = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let address = gateway.local_addr().unwrap();
        let worker = thread::spawn(move || {
            let (mut stream, _) = gateway.accept().unwrap();
            let mut line = Vec::new();
            std::io::BufReader::new(stream.try_clone().unwrap())
                .read_until(b'\n', &mut line)
                .unwrap();
            stream.write_all(&[1]).unwrap();
        });
        let port = free_dual_stack_port();
        let mut runtime = PortForwardRuntime::new(address, "5".repeat(64));

        runtime.reconcile(vec![snapshot(port, 1, true)]);

        assert!(!runtime.ports.contains_key(&port));
        assert!(TcpListener::bind((Ipv4Addr::LOCALHOST, port)).is_ok());
        assert!(TcpListener::bind((Ipv6Addr::LOCALHOST, port)).is_ok());
        worker.join().unwrap();
    }

    #[test]
    fn unavailable_gateway_never_binds_projected_ports() {
        let gateway = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let address = gateway.local_addr().unwrap();
        drop(gateway);
        let port = free_dual_stack_port();
        let mut runtime = PortForwardRuntime::new(address, "5".repeat(64));

        runtime.reconcile(vec![snapshot(port, 1, true)]);

        assert!(!runtime.ports.contains_key(&port));
        assert!(TcpListener::bind((Ipv4Addr::LOCALHOST, port)).is_ok());
        assert!(TcpListener::bind((Ipv6Addr::LOCALHOST, port)).is_ok());
    }

    #[test]
    fn local_conflict_is_nonfatal_and_retries_on_new_generation() {
        let port = free_dual_stack_port();
        let conflict = TcpListener::bind((Ipv4Addr::LOCALHOST, port)).unwrap();
        let (_gateway, address, capability) = authenticated_gateway();
        let mut runtime = PortForwardRuntime::new(address, capability);
        runtime.reconcile(vec![snapshot(port, 1, true)]);
        assert!(!runtime.ports.contains_key(&port));
        drop(conflict);
        runtime.reconcile(vec![snapshot(port, 2, true)]);
        assert!(runtime.ports.contains_key(&port));
    }
}
