//! Byte-only local and remote carriers for the candidate canonical Axis Link endpoint.

use std::collections::VecDeque;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use interprocess::local_socket::traits::{Listener as _, Stream as _};
use interprocess::TryClone as _;

use super::attachment::VerifiedPrincipal;
use super::core::{encode_frame, FrameDecoder};
use super::generated::{Envelope, TransportPrincipal};

const OWNER_SOCKET_MODE: u32 = 0o600;
/// Avoid busy-spinning while a nonblocking local carrier has no I/O progress.
const TRANSPORT_TASK_PARK_TIMEOUT: Duration = Duration::from_millis(1);

fn wait_for_transport_io(stop: &AtomicBool) {
    if !stop.load(Ordering::Acquire) {
        std::thread::park_timeout(TRANSPORT_TASK_PARK_TIMEOUT);
    }
}

pub fn canonical_endpoint_path() -> PathBuf {
    crate::api::link_socket_path()
}

pub struct LocalEndpoint {
    path: PathBuf,
    listener: crate::ipc::LocalListener,
    identity: crate::ipc::SocketFileIdentity,
}

impl LocalEndpoint {
    pub fn bind() -> io::Result<Self> {
        Self::bind_at(canonical_endpoint_path())
    }

    pub fn bind_at(path: PathBuf) -> io::Result<Self> {
        crate::ipc::prepare_socket_path(&path, |path| {
            format!("Axis Link endpoint is already active at {}", path.display())
        })?;
        let listener = crate::ipc::bind_local_listener(&path)?;
        if let Err(error) = crate::ipc::restrict_socket_permissions(&path, OWNER_SOCKET_MODE)
            .and_then(|()| verify_endpoint_owner_mode(&path))
        {
            drop(listener);
            let _ = std::fs::remove_file(&path);
            return Err(error);
        }
        let identity = crate::ipc::socket_file_identity(&path)?;
        Ok(Self {
            path,
            listener,
            identity,
        })
    }

    pub fn accept(&self) -> io::Result<LocalConnection> {
        let stream = self.listener.accept()?;
        let principal = crate::platform::axis_link_verify_owner_peer(&stream)?;
        Ok(LocalConnection::new(stream, principal))
    }

    #[cfg(unix)]
    pub fn set_nonblocking_accept(&self) -> io::Result<()> {
        use interprocess::local_socket::ListenerNonblockingMode;
        self.listener
            .set_nonblocking(ListenerNonblockingMode::Accept)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn remove_socket_if_owned(&self) -> io::Result<()> {
        crate::ipc::remove_socket_file_if_owned(&self.path, &self.identity)
    }
}

impl Drop for LocalEndpoint {
    fn drop(&mut self) {
        let _ = crate::ipc::remove_socket_file_if_owned(&self.path, &self.identity);
    }
}

pub struct LocalConnection {
    stream: crate::ipc::LocalStream,
    decoder: FrameDecoder,
    pending: VecDeque<Envelope>,
    principal: VerifiedPrincipal,
}

impl LocalConnection {
    fn new(stream: crate::ipc::LocalStream, principal: VerifiedPrincipal) -> Self {
        Self {
            stream,
            decoder: FrameDecoder::default(),
            pending: VecDeque::new(),
            principal,
        }
    }

    pub fn connect() -> io::Result<Self> {
        Self::connect_at(&canonical_endpoint_path())
    }

    pub fn connect_at(path: &Path) -> io::Result<Self> {
        verify_endpoint_owner_mode(path)?;
        let stream = crate::ipc::connect_local_stream(path)?;
        let principal = crate::platform::axis_link_verify_owner_server(&stream)?;
        Ok(Self::new(stream, principal))
    }

    pub fn principal(&self) -> TransportPrincipal {
        self.principal.proto()
    }

    pub(crate) fn verified_principal(&self) -> &VerifiedPrincipal {
        &self.principal
    }

    pub fn set_read_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        self.stream.set_recv_timeout(timeout)
    }

    pub(crate) fn set_nonblocking(&self) -> io::Result<()> {
        self.stream.set_nonblocking(true)
    }

    pub(crate) fn write_partial(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.stream.write(bytes)
    }

    pub fn write_envelope(&mut self, envelope: &Envelope) -> io::Result<()> {
        let frame = encode_frame(envelope)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, format!("{error:?}")))?;
        self.stream.write_all(&frame)
    }

    pub fn read_envelope(&mut self) -> io::Result<Option<Envelope>> {
        if let Some(envelope) = self.pending.pop_front() {
            return Ok(Some(envelope));
        }
        let mut bytes = [0_u8; 16 * 1024];
        loop {
            let read = self.stream.read(&mut bytes)?;
            if read == 0 {
                std::mem::take(&mut self.decoder)
                    .finish()
                    .map_err(|error| {
                        io::Error::new(io::ErrorKind::UnexpectedEof, format!("{error:?}"))
                    })?;
                return Ok(None);
            }
            let mut decoded = self.decoder.push(&bytes[..read]).map_err(|error| {
                io::Error::new(io::ErrorKind::InvalidData, format!("{error:?}"))
            })?;
            if !decoded.is_empty() {
                let first = decoded.remove(0);
                self.pending.extend(decoded);
                return Ok(Some(first));
            }
        }
    }

    pub fn try_clone(&self) -> io::Result<Self> {
        Ok(Self::new(self.stream.try_clone()?, self.principal.clone()))
    }

    pub fn into_stream(self) -> crate::ipc::LocalStream {
        self.stream
    }

    pub fn spawn_tasks(mut self) -> io::Result<TransportTasks> {
        let mut write_stream = self.stream.try_clone()?;
        self.stream.set_nonblocking(true)?;
        write_stream.set_nonblocking(true)?;
        let stop = Arc::new(AtomicBool::new(false));
        let (inbound_tx, inbound) = tokio::sync::mpsc::channel(64);
        let (outbound, mut outbound_rx) = tokio::sync::mpsc::channel::<Envelope>(64);
        #[cfg(test)]
        let worker_exit_mask = Arc::new(std::sync::atomic::AtomicU8::new(0));
        #[cfg(test)]
        let writer_would_block = Arc::new(AtomicBool::new(false));
        let reader_stop = stop.clone();
        #[cfg(test)]
        let reader_exit_mask = worker_exit_mask.clone();
        let reader = tokio::task::spawn_blocking(move || {
            while !reader_stop.load(Ordering::Acquire) {
                match self.read_envelope() {
                    Ok(Some(envelope)) => {
                        if inbound_tx.blocking_send(Ok(envelope)).is_err() {
                            break;
                        }
                    }
                    Ok(None) => break,
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                        wait_for_transport_io(&reader_stop);
                    }
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                    Err(error) => {
                        let _ = inbound_tx.blocking_send(Err(error));
                        break;
                    }
                }
            }
            #[cfg(test)]
            reader_exit_mask.fetch_or(0b01, Ordering::Release);
        });
        let writer_stop = stop.clone();
        #[cfg(test)]
        let writer_exit_mask = worker_exit_mask.clone();
        #[cfg(test)]
        let writer_would_block_seen = writer_would_block.clone();
        let writer = tokio::task::spawn_blocking(move || {
            'writer: while !writer_stop.load(Ordering::Acquire) {
                let Some(envelope) = outbound_rx.blocking_recv() else {
                    break;
                };
                let Ok(frame) = encode_frame(&envelope) else {
                    break;
                };
                let mut offset = 0;
                while offset < frame.len() && !writer_stop.load(Ordering::Acquire) {
                    match write_stream.write(&frame[offset..]) {
                        Ok(0) => break 'writer,
                        Ok(written) => offset += written,
                        Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                            #[cfg(test)]
                            writer_would_block_seen.store(true, Ordering::Release);
                            wait_for_transport_io(&writer_stop);
                        }
                        Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                        Err(_) => break 'writer,
                    }
                }
            }
            #[cfg(test)]
            writer_exit_mask.fetch_or(0b10, Ordering::Release);
        });
        Ok(TransportTasks {
            inbound,
            outbound,
            stop,
            reader,
            writer,
            #[cfg(test)]
            worker_exit_mask,
            #[cfg(test)]
            writer_would_block,
        })
    }
}

pub struct TransportTasks {
    pub inbound: tokio::sync::mpsc::Receiver<io::Result<Envelope>>,
    pub outbound: tokio::sync::mpsc::Sender<Envelope>,
    stop: Arc<AtomicBool>,
    reader: tokio::task::JoinHandle<()>,
    writer: tokio::task::JoinHandle<()>,
    #[cfg(test)]
    worker_exit_mask: Arc<std::sync::atomic::AtomicU8>,
    #[cfg(test)]
    writer_would_block: Arc<AtomicBool>,
}

impl TransportTasks {
    #[cfg(test)]
    fn worker_exit_mask_for_test(&self) -> Arc<std::sync::atomic::AtomicU8> {
        self.worker_exit_mask.clone()
    }

    #[cfg(test)]
    fn writer_would_block_for_test(&self) -> Arc<AtomicBool> {
        self.writer_would_block.clone()
    }

    pub async fn hard_close(self) {
        let Self {
            inbound,
            outbound,
            stop,
            reader,
            writer,
            ..
        } = self;
        stop.store(true, Ordering::Release);
        drop(inbound);
        drop(outbound);
        let _ = tokio::join!(reader, writer);
    }

    pub async fn flush_close(self) {
        let Self {
            inbound,
            outbound,
            stop,
            reader,
            writer,
            ..
        } = self;
        drop(inbound);
        drop(outbound);
        let _ = writer.await;
        stop.store(true, Ordering::Release);
        let _ = reader.await;
    }
}

/// OpenSSH and NetBird adapters call this in each direction. It copies bytes only.
/// Flush each chunk because the remote helper's stdout is a long-lived pipe;
/// waiting for EOF would otherwise strand handshake frames in stdio buffering.
pub fn bridge_unchanged(mut source: impl Read, mut destination: impl Write) -> io::Result<u64> {
    let mut buffer = [0_u8; 16 * 1024];
    let mut total = 0_u64;
    loop {
        let count = match source.read(&mut buffer) {
            Ok(0) => return Ok(total),
            Ok(count) => count,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        destination.write_all(&buffer[..count])?;
        destination.flush()?;
        total = total.saturating_add(count as u64);
    }
}

#[cfg(unix)]
fn verify_endpoint_owner_mode(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::{FileTypeExt as _, MetadataExt as _};

    let metadata = std::fs::metadata(path)?;
    if !metadata.file_type().is_socket()
        || metadata.uid() != unsafe { libc::geteuid() }
        || metadata.mode() & 0o777 != OWNER_SOCKET_MODE
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Axis Link endpoint is not an owner-only socket",
        ));
    }
    Ok(())
}

#[cfg(windows)]
fn verify_endpoint_owner_mode(path: &Path) -> io::Result<()> {
    // The named-pipe client SID is checked on the connected handle. The marker
    // exists only for endpoint ownership/lifecycle cleanup and carries no authority.
    std::fs::metadata(path).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::axis_link_v1::generated::{envelope, Ping, Priority};
    use std::sync::mpsc;

    fn temp_path(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "axis-link-{name}-{}-{}.sock",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ))
    }

    fn ping(message_id: u64) -> Envelope {
        Envelope {
            protocol_major: 1,
            protocol_minor: 0,
            server_instance_id: vec![1; 16],
            attachment_id: vec![2; 16],
            message_id,
            priority: Priority::Control as i32,
            body: Some(envelope::Body::Ping(Ping { token: message_id })),
        }
    }

    #[cfg(unix)]
    #[test]
    fn local_endpoint_is_owner_only_and_verifies_peer_principal() {
        use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};

        let path = temp_path("owner");
        let endpoint = LocalEndpoint::bind_at(path.clone()).unwrap();
        let metadata = std::fs::metadata(&path).unwrap();
        assert_eq!(metadata.permissions().mode() & 0o777, OWNER_SOCKET_MODE);
        assert_eq!(metadata.uid(), unsafe { libc::geteuid() });

        let client = std::thread::spawn(move || LocalConnection::connect_at(&path).unwrap());
        let server = endpoint.accept().unwrap();
        let client = client.join().unwrap();
        assert_eq!(client.principal(), server.principal());
    }

    #[test]
    fn local_endpoint_keeps_multiple_clients_independent() {
        let path = temp_path("multiple");
        let endpoint = LocalEndpoint::bind_at(path.clone()).unwrap();
        let (tx, rx) = mpsc::channel();
        for id in 1..=2 {
            let path = path.clone();
            let tx = tx.clone();
            std::thread::spawn(move || {
                let mut client = LocalConnection::connect_at(&path).unwrap();
                client.write_envelope(&ping(id)).unwrap();
                tx.send(id).unwrap();
            });
            let mut server = endpoint.accept().unwrap();
            assert_eq!(server.read_envelope().unwrap().unwrap(), ping(id));
        }
        assert_eq!((rx.recv().unwrap() + rx.recv().unwrap()), 3);
    }

    #[tokio::test]
    async fn bounded_reader_writer_tasks_exchange_link_envelopes_and_hard_close() {
        let path = temp_path("tasks");
        let endpoint = LocalEndpoint::bind_at(path.clone()).unwrap();
        let client = std::thread::spawn(move || LocalConnection::connect_at(&path).unwrap());
        let server = endpoint.accept().unwrap();
        let client = client.join().unwrap();
        let mut server_tasks = server.spawn_tasks().unwrap();
        let client_tasks = client.spawn_tasks().unwrap();

        client_tasks.outbound.send(ping(7)).await.unwrap();
        assert_eq!(server_tasks.inbound.recv().await.unwrap().unwrap(), ping(7));
        client_tasks.hard_close().await;
        server_tasks.hard_close().await;
    }

    struct Fragments {
        chunks: VecDeque<Vec<u8>>,
    }

    impl Read for Fragments {
        fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
            let Some(mut chunk) = self.chunks.pop_front() else {
                return Ok(0);
            };
            let count = chunk.len().min(output.len());
            output[..count].copy_from_slice(&chunk[..count]);
            if count < chunk.len() {
                self.chunks.push_front(chunk.split_off(count));
            }
            Ok(count)
        }
    }

    fn large_frame(message_id: u64) -> Envelope {
        Envelope {
            message_id,
            body: Some(envelope::Body::StreamData(
                crate::protocol::axis_link_v1::generated::StreamData {
                    stream_id: 1,
                    offset: 0,
                    data: vec![0; 256 * 1024],
                },
            )),
            ..ping(message_id)
        }
    }

    #[tokio::test]
    async fn link_carrier_bounded_close() {
        let path = temp_path("bounded-close");
        let endpoint = LocalEndpoint::bind_at(path.clone()).unwrap();
        let client = std::thread::spawn(move || LocalConnection::connect_at(&path).unwrap());
        let peer = endpoint.accept().unwrap();
        let client = client.join().unwrap();
        let tasks = client.spawn_tasks().unwrap();
        let worker_exits = tasks.worker_exit_mask_for_test();
        let writer_would_block = tasks.writer_would_block_for_test();

        for message_id in 1..=128 {
            if tasks.outbound.try_send(large_frame(message_id)).is_err() {
                break;
            }
        }
        tokio::time::timeout(Duration::from_secs(3), async {
            while !writer_would_block.load(Ordering::Acquire) {
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        })
        .await
        .expect("non-reading peer must backpressure the writer");

        tokio::time::timeout(Duration::from_secs(3), tasks.hard_close())
            .await
            .expect("hard close must await both cooperative workers");
        assert_eq!(worker_exits.load(Ordering::Acquire), 0b11);
        drop(peer);
    }

    #[test]
    fn link_full_app_product_parity_bridge_preserves_fragmented_and_coalesced_bytes() {
        let frames = [
            encode_frame(&ping(1)).unwrap(),
            encode_frame(&ping(2)).unwrap(),
            encode_frame(&ping(3)).unwrap(),
        ];
        let expected = frames.concat();
        let source = Fragments {
            chunks: VecDeque::from([
                expected[..3].to_vec(),
                expected[3..19].to_vec(),
                expected[19..].to_vec(),
            ]),
        };
        let mut openssh = Vec::new();
        assert_eq!(
            bridge_unchanged(source, &mut openssh).unwrap(),
            expected.len() as u64
        );
        assert_eq!(openssh, expected);

        let mut netbird = Vec::new();
        assert_eq!(
            bridge_unchanged(openssh.as_slice(), &mut netbird).unwrap(),
            expected.len() as u64
        );
        assert_eq!(netbird, expected);
    }

    #[derive(Default)]
    struct BufferedUntilFlush {
        pending: Vec<u8>,
        committed: Vec<u8>,
        flushes: usize,
    }

    impl Write for BufferedUntilFlush {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.pending.extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            self.committed.append(&mut self.pending);
            self.flushes += 1;
            Ok(())
        }
    }

    #[test]
    fn long_lived_stdio_carrier_flushes_without_waiting_for_eof() {
        let expected = encode_frame(&ping(4)).unwrap();
        let mut destination = BufferedUntilFlush::default();
        assert_eq!(
            bridge_unchanged(expected.as_slice(), &mut destination).unwrap(),
            expected.len() as u64
        );
        assert_eq!(destination.committed, expected);
        assert!(destination.pending.is_empty());
        assert!(destination.flushes > 0);
    }

    #[cfg(unix)]
    #[test]
    fn deterministic_stdio_carrier_process_preserves_link_frames_exactly() {
        use std::process::{Command, Stdio};

        let frames = [
            encode_frame(&ping(11)).unwrap(),
            encode_frame(&ping(12)).unwrap(),
            encode_frame(&ping(13)).unwrap(),
        ];
        let expected = frames.concat();
        let source = Fragments {
            chunks: VecDeque::from([
                expected[..1].to_vec(),
                expected[1..7].to_vec(),
                expected[7..29].to_vec(),
                expected[29..].to_vec(),
            ]),
        };
        let mut child = Command::new("sh")
            .args(["-c", "exec cat"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdin = child.stdin.take().unwrap();
        assert_eq!(
            bridge_unchanged(source, &mut stdin).unwrap(),
            expected.len() as u64
        );
        drop(stdin);
        let mut received = Vec::new();
        assert_eq!(
            bridge_unchanged(child.stdout.take().unwrap(), &mut received).unwrap(),
            expected.len() as u64
        );
        assert!(child.wait().unwrap().success());
        assert_eq!(received, expected);

        let mut decoder = FrameDecoder::default();
        assert_eq!(
            decoder.push(&received).unwrap(),
            [ping(11), ping(12), ping(13)]
        );
        decoder.finish().unwrap();
    }
}
