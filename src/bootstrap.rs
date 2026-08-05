use std::io::{self, Read};
use std::time::{SystemTime, UNIX_EPOCH};

use prost::Message;

use crate::protocol::axis_link_v1::generated::{
    SignedUpdateManifest, TargetArch, TargetOs, UpdateChannel, UpdateManifest,
};
use crate::protocol::axis_link_v1::update_manifest_verifier::{
    UpdateManifestPolicy, UpdateManifestVerificationError,
};

const MAX_ENVELOPE: u32 = 16_512;
const MAX_ARTIFACT: u32 = 256 * 1024 * 1024;
const OWNER: [u8; 16] = *b"axis-bootstrap01";
const OWNED_MARKER_PREFIX: &str = "--axis-bootstrap-owned=";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct OwnedMarker {
    pub(crate) transaction_id: String,
    pub(crate) ownership_epoch: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Command {
    Probe,
    Install(TargetOs, TargetArch, UpdateChannel),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Error {
    InvalidTarget = 10,
    BadFraming = 11,
    BadManifest = 12,
    BadSignature = 13,
    TargetMismatch = 14,
    RollbackRejected = 15,
    DigestMismatch = 16,
    InstallFailed = 17,
    StartFailed = 18,
}

impl Error {
    fn name(self) -> &'static str {
        match self {
            Self::InvalidTarget => "INVALID_TARGET",
            Self::BadFraming => "BAD_FRAMING",
            Self::BadManifest => "BAD_MANIFEST",
            Self::BadSignature => "BAD_SIGNATURE",
            Self::TargetMismatch => "TARGET_MISMATCH",
            Self::RollbackRejected => "ROLLBACK_REJECTED",
            Self::DigestMismatch => "DIGEST_MISMATCH",
            Self::InstallFailed => "INSTALL_FAILED",
            Self::StartFailed => "START_FAILED",
        }
    }
}

pub(crate) fn maybe_run(args: &[String]) -> io::Result<Option<i32>> {
    if args.get(1).map(String::as_str) != Some("__bootstrap") {
        return Ok(None);
    }
    let command = match parse(args) {
        Ok(command) => command,
        Err(error) => return Ok(Some(emit_error(error))),
    };
    Ok(Some(match run(command) {
        Ok(()) => 0,
        Err(error) => emit_error(error),
    }))
}

pub(crate) fn parse_owned_marker(args: &[String]) -> io::Result<Option<OwnedMarker>> {
    let markers = args
        .iter()
        .filter_map(|arg| arg.strip_prefix(OWNED_MARKER_PREFIX))
        .collect::<Vec<_>>();
    if markers.is_empty() {
        return Ok(None);
    }
    if markers.len() != 1 || args.get(1).map(String::as_str) != Some("server") {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid bootstrap ownership marker",
        ));
    }
    let (transaction_id, epoch) = markers[0].split_once(':').ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid bootstrap ownership marker",
        )
    })?;
    if transaction_id.len() != 32
        || !transaction_id
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid bootstrap ownership marker",
        ));
    }
    let ownership_epoch = epoch
        .parse::<u64>()
        .ok()
        .filter(|value| *value != 0)
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid bootstrap ownership marker",
            )
        })?;
    Ok(Some(OwnedMarker {
        transaction_id: transaction_id.to_owned(),
        ownership_epoch,
    }))
}

pub(crate) fn launch_active_if_needed(args: &[std::ffi::OsString]) -> io::Result<()> {
    let root = crate::session::data_dir().join("axis-link-update");
    let Some(active) =
        crate::server::update::resolve_active_executable(&root).map_err(io::Error::other)?
    else {
        return Ok(());
    };
    if crate::server::update::executable_matches_active(&active).map_err(io::Error::other)? {
        return Ok(());
    }
    Err(crate::platform::exec_exact(active.file, &active.path, args))
}

fn parse(args: &[String]) -> Result<Command, Error> {
    match args
        .get(2..)
        .map(|v| v.iter().map(String::as_str).collect::<Vec<_>>())
    {
        Some(v) if v == ["probe", "--format", "axis-bootstrap-v1"] => Ok(Command::Probe),
        Some(v)
            if v.len() == 7
                && v[0] == "install"
                && v[1] == "--target-os"
                && v[3] == "--target-arch"
                && v[5] == "--channel" =>
        {
            let os = match v[2] {
                "TARGET_OS_LINUX" => TargetOs::Linux,
                "TARGET_OS_MACOS" => TargetOs::Macos,
                "TARGET_OS_WINDOWS" => TargetOs::Windows,
                _ => return Err(Error::InvalidTarget),
            };
            let arch = match v[4] {
                "TARGET_ARCH_X86_64" => TargetArch::X8664,
                "TARGET_ARCH_AARCH64" => TargetArch::Aarch64,
                _ => return Err(Error::InvalidTarget),
            };
            let channel = match v[6] {
                "UPDATE_CHANNEL_STABLE" => UpdateChannel::Stable,
                "UPDATE_CHANNEL_PREVIEW" => UpdateChannel::Preview,
                _ => return Err(Error::InvalidTarget),
            };
            Ok(Command::Install(os, arch, channel))
        }
        _ => Err(Error::InvalidTarget),
    }
}

fn run(command: Command) -> Result<(), Error> {
    println!(
        "AXIS_BOOTSTRAP/1 TARGET {} {}",
        current_target_os(),
        current_target_arch()
    );
    state("PROBE_TARGET");
    if matches!(command, Command::Probe) {
        require_eof(&mut io::stdin())?;
        if crate::server::autodetect::link_endpoint_accepts_hello(&crate::api::link_socket_path())
            .unwrap_or(false)
        {
            ready();
            return Ok(());
        }
        return Err(Error::StartFailed);
    }
    if crate::server::autodetect::link_endpoint_accepts_hello(&crate::api::link_socket_path())
        .unwrap_or(false)
    {
        return Err(Error::StartFailed);
    }
    let Command::Install(os, arch, channel) = command else {
        unreachable!()
    };
    install(os, arch, channel)
}

fn install(os: TargetOs, arch: TargetArch, channel: UpdateChannel) -> Result<(), Error> {
    if os.as_str_name() != current_target_os() || arch.as_str_name() != current_target_arch() {
        return Err(Error::TargetMismatch);
    }
    state("OFFER_SIGNED_MANIFEST");
    let mut input = io::stdin().lock();
    let envelope = read_block(&mut input, MAX_ENVELOPE)?;
    let signed =
        SignedUpdateManifest::decode(envelope.as_slice()).map_err(|_| Error::BadManifest)?;
    if signed.encode_to_vec() != envelope {
        return Err(Error::BadManifest);
    }

    let manifest = UpdateManifest::decode(signed.manifest_protobuf.as_slice())
        .map_err(|_| Error::BadManifest)?;
    if manifest.encode_to_vec() != signed.manifest_protobuf
        || manifest.size == 0
        || manifest.size > MAX_ARTIFACT as u64
        || manifest.sha256.len() != 32
    {
        return Err(Error::BadManifest);
    }
    let root = crate::session::data_dir().join("axis-link-update");
    let mut coordinator =
        crate::server::update::UpdateCoordinator::open(&root).map_err(|_| Error::InstallFailed)?;
    let highest = coordinator
        .status()
        .activated_sequences
        .iter()
        .find(|v| {
            v.channel
                == if channel == UpdateChannel::Stable {
                    "stable"
                } else {
                    "preview"
                }
        })
        .map_or(0, |v| v.highest_sequence);
    let policy = UpdateManifestPolicy {
        now_unix_seconds: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| Error::TargetMismatch)?
            .as_secs(),
        expected_channel: channel,
        target_triple: crate::build_info::TARGET_TRIPLE,
        target_os: os,
        target_arch: arch,
        protocol_major: crate::protocol::axis_link_v1::generated::PROTOCOL_MAJOR,
        protocol_minor: 0,
        highest_activated_sequence: highest,
    };
    let object_id = format!(
        "bootstrap-{}",
        manifest.sha256[..16]
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
    );
    let identity = coordinator
        .manifest_verifier()
        .map_err(|_| Error::BadSignature)?
        .verify_metadata(
            &signed,
            &object_id,
            manifest.size,
            &manifest.sha256,
            &policy,
        )
        .map_err(map_verify)?;

    state("TRANSFER_ARTIFACT");
    let size = read_len(&mut input, MAX_ARTIFACT)?;
    if size as u64 != manifest.size {
        return Err(Error::DigestMismatch);
    }
    coordinator
        .receive_verified_artifact(
            &mut input,
            object_id.clone(),
            &OWNER,
            signed,
            identity.clone(),
            manifest.size,
            &manifest.sha256,
        )
        .map_err(|_| Error::InstallFailed)?;
    if let Err(error) = require_eof(&mut input) {
        let _ = coordinator.remove_staged_artifact(&OWNER, &object_id);
        return Err(error);
    }
    state("VERIFY");

    if coordinator.status().active.is_some() {
        coordinator
            .remove_staged_artifact(&OWNER, &object_id)
            .map_err(|_| Error::InstallFailed)?;
        return Err(Error::StartFailed);
    }
    if coordinator
        .active_artifact()
        .map_err(|_| Error::InstallFailed)?
        .is_some()
    {
        return activate_existing(coordinator, root, object_id, manifest);
    }
    let (transaction_id, ownership_epoch) = transaction_identity()?;
    coordinator
        .prepare_initial_activation(transaction_id.clone(), &OWNER, &object_id, ownership_epoch)
        .map_err(|_| Error::InstallFailed)?;
    state("ATOMIC_INSTALL");
    coordinator
        .commit_initial_activation_pointer(&transaction_id)
        .map_err(|_| Error::InstallFailed)?;
    let (executable, path) = coordinator
        .reopen_active_executable()
        .map_err(|_| Error::InstallFailed)?;
    drop(coordinator);

    state("START_LINK_SERVER");
    let marker = format!("{OWNED_MARKER_PREFIX}{transaction_id}:{ownership_epoch}");
    let launch = crate::server::autodetect::spawn_server_daemon_from_verified_path_with_marker(
        executable,
        path,
        Some(&marker),
    );
    if launched_endpoint_matches_manifest(launch, &manifest) {
        ready();
        return Ok(());
    }
    let mut coordinator = reopen_coordinator_after_termination(&root)?;
    if coordinator.status().active.is_none() {
        return restart_owned_candidate(coordinator, &manifest);
    }
    coordinator
        .recover_failed_startup()
        .map_err(|_| Error::StartFailed)?;
    Err(Error::StartFailed)
}

#[cfg(unix)]
fn activate_existing(
    mut coordinator: crate::server::update::UpdateCoordinator,
    root: std::path::PathBuf,
    object_id: String,
    manifest: UpdateManifest,
) -> Result<(), Error> {
    let prior = coordinator
        .active_artifact()
        .map_err(|_| Error::InstallFailed)?
        .ok_or(Error::InstallFailed)?;
    let (transaction_id, ownership_epoch) = transaction_identity()?;
    if coordinator
        .prepare_activation(
            transaction_id.clone(),
            &OWNER,
            &object_id,
            Vec::new(),
            ownership_epoch,
        )
        .is_err()
    {
        let _ = coordinator.remove_staged_artifact(&OWNER, &object_id);
        return Err(Error::InstallFailed);
    }
    if coordinator.mark_activation_ready(&transaction_id).is_err() {
        let _ = coordinator.fail(&transaction_id);
        let _ = coordinator.remove_staged_artifact(&OWNER, &object_id);
        return Err(Error::InstallFailed);
    }
    state("ATOMIC_INSTALL");
    if coordinator.commit(&transaction_id).is_err()
        || coordinator
            .commit_activation_pointer(&transaction_id)
            .is_err()
    {
        let _ = coordinator.fail(&transaction_id);
        let _ = coordinator.remove_staged_artifact(&OWNER, &object_id);
        return Err(Error::InstallFailed);
    }
    let (executable, path) = coordinator
        .reopen_active_executable()
        .map_err(|_| Error::InstallFailed)?;
    drop(coordinator);

    state("START_LINK_SERVER");
    let marker = format!("{OWNED_MARKER_PREFIX}{transaction_id}:{ownership_epoch}");
    let launch = crate::server::autodetect::spawn_server_daemon_from_verified_path_with_marker(
        executable,
        path,
        Some(&marker),
    );
    if launched_endpoint_matches_manifest(launch, &manifest) {
        ready();
        return Ok(());
    }
    let mut reopened = reopen_coordinator_after_termination(&root)?;
    let Some(active) = reopened.status().active else {
        return restart_owned_candidate(reopened, &manifest);
    };
    if active.transaction_id != transaction_id || active.ownership_epoch != ownership_epoch {
        return Err(Error::StartFailed);
    }
    reopened
        .begin_pointer_rollback(&transaction_id)
        .and_then(|()| reopened.finish_pointer_rollback(&transaction_id))
        .map_err(|_| Error::StartFailed)?;
    let restored = reopened
        .active_artifact()
        .map_err(|_| Error::StartFailed)?
        .ok_or(Error::StartFailed)?;
    if restored.identity != prior.identity || restored.artifact_sha256 != prior.artifact_sha256 {
        return Err(Error::StartFailed);
    }
    Err(Error::StartFailed)
}

#[cfg(not(unix))]
fn activate_existing(
    mut coordinator: crate::server::update::UpdateCoordinator,
    _root: std::path::PathBuf,
    object_id: String,
    _manifest: UpdateManifest,
) -> Result<(), Error> {
    // Windows cannot yet prove exact candidate endpoint ownership. Fail before COMMIT.
    coordinator
        .remove_staged_artifact(&OWNER, &object_id)
        .map_err(|_| Error::InstallFailed)?;
    Err(Error::StartFailed)
}

fn restart_owned_candidate(
    coordinator: crate::server::update::UpdateCoordinator,
    manifest: &UpdateManifest,
) -> Result<(), Error> {
    if endpoint_matches_manifest(manifest) {
        ready();
        return Ok(());
    }
    let (executable, path) = coordinator
        .reopen_active_executable()
        .map_err(|_| Error::StartFailed)?;
    drop(coordinator);
    let launch = crate::server::autodetect::spawn_server_daemon_from_verified_path_with_marker(
        executable, path, None,
    );
    if !launched_endpoint_matches_manifest(launch, manifest) {
        return Err(Error::StartFailed);
    }
    ready();
    Ok(())
}

fn endpoint_matches_manifest(manifest: &UpdateManifest) -> bool {
    crate::server::autodetect::link_endpoint_matches_product(
        &crate::api::link_socket_path(),
        Some(manifest),
    )
    .unwrap_or(false)
}

fn launched_endpoint_matches_manifest(
    launch: io::Result<crate::platform::ManagedDaemonLaunch>,
    manifest: &UpdateManifest,
) -> bool {
    let matches = endpoint_matches_manifest(manifest);
    #[cfg(unix)]
    if !matches {
        if let Ok(launch) = &launch {
            let _ = crate::platform::terminate_managed_daemon(launch);
        }
    }
    #[cfg(not(unix))]
    let _ = launch;
    matches
}

fn transaction_identity() -> Result<(String, u64), Error> {
    transaction_identity_with(|| crate::protocol::axis_link_v1::new_identity())
        .map_err(|_| Error::InstallFailed)
}

fn transaction_identity_with(
    mut identity: impl FnMut() -> io::Result<[u8; 16]>,
) -> io::Result<(String, u64)> {
    let transaction = identity()?;
    let epoch_identity = identity()?;
    let mut epoch = [0_u8; 8];
    epoch.copy_from_slice(&epoch_identity[..8]);
    let epoch = u64::from_be_bytes(epoch);
    if transaction == [0; 16] || epoch == 0 {
        return Err(io::Error::other("invalid zero bootstrap identity"));
    }
    Ok((
        transaction
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect(),
        epoch,
    ))
}

#[cfg(unix)]
fn reopen_coordinator_after_termination(
    root: &std::path::Path,
) -> Result<crate::server::update::UpdateCoordinator, Error> {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        match crate::server::update::UpdateCoordinator::open(root) {
            Ok(coordinator) => return Ok(coordinator),
            Err(crate::server::update::UpdateError::Busy)
                if std::time::Instant::now() < deadline =>
            {
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            Err(_) => return Err(Error::StartFailed),
        }
    }
}

#[cfg(not(unix))]
fn reopen_coordinator_after_termination(
    root: &std::path::Path,
) -> Result<crate::server::update::UpdateCoordinator, Error> {
    crate::server::update::UpdateCoordinator::open(root).map_err(|_| Error::StartFailed)
}

fn map_verify(error: UpdateManifestVerificationError) -> Error {
    match error {
        UpdateManifestVerificationError::InvalidStructure
        | UpdateManifestVerificationError::NonCanonicalManifest => Error::BadManifest,
        UpdateManifestVerificationError::PolicyMismatch
        | UpdateManifestVerificationError::WrongTarget => Error::TargetMismatch,
        UpdateManifestVerificationError::Rollback => Error::RollbackRejected,
        UpdateManifestVerificationError::ArtifactMismatch => Error::DigestMismatch,
        _ => Error::BadSignature,
    }
}

fn read_len(input: &mut impl Read, max: u32) -> Result<u32, Error> {
    let mut bytes = [0; 4];
    input
        .read_exact(&mut bytes)
        .map_err(|_| Error::BadFraming)?;
    let len = u32::from_be_bytes(bytes);
    if len == 0 || len > max {
        return Err(Error::BadFraming);
    }
    Ok(len)
}
fn read_block(input: &mut impl Read, max: u32) -> Result<Vec<u8>, Error> {
    let len = read_len(input, max)?;
    let mut value = vec![0; len as usize];
    input
        .read_exact(&mut value)
        .map_err(|_| Error::BadFraming)?;
    Ok(value)
}
fn require_eof(input: &mut impl Read) -> Result<(), Error> {
    let mut byte = [0];
    match input.read(&mut byte) {
        Ok(0) => Ok(()),
        Ok(_) => Err(Error::BadFraming),
        Err(_) => Err(Error::BadFraming),
    }
}
fn current_target_os() -> &'static str {
    if cfg!(target_os = "linux") {
        "TARGET_OS_LINUX"
    } else if cfg!(target_os = "macos") {
        "TARGET_OS_MACOS"
    } else {
        "TARGET_OS_WINDOWS"
    }
}
fn current_target_arch() -> &'static str {
    if cfg!(target_arch = "x86_64") {
        "TARGET_ARCH_X86_64"
    } else {
        "TARGET_ARCH_AARCH64"
    }
}
fn state(value: &str) {
    println!("AXIS_BOOTSTRAP/1 STATE {value}");
}
fn ready() {
    println!("AXIS_BOOTSTRAP/1 READY 1 0");
}
fn emit_error(error: Error) -> i32 {
    println!("AXIS_BOOTSTRAP/1 ERROR {}", error.name());
    error as i32
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bootstrap_initialization_fails_closed_when_entropy_fails_or_is_zero() {
        let unavailable = transaction_identity_with(|| {
            Err(io::Error::new(
                io::ErrorKind::NotFound,
                "injected entropy failure",
            ))
        });
        assert_eq!(unavailable.unwrap_err().kind(), io::ErrorKind::NotFound);

        let mut identities = [[1; 16], [0; 16]].into_iter();
        assert!(transaction_identity_with(|| Ok(identities.next().unwrap())).is_err());
        assert!(transaction_identity_with(|| Ok([0; 16])).is_err());
    }

    #[test]
    fn parser_is_closed() {
        let a = |tail: &[&str]| {
            std::iter::once("axis")
                .chain(std::iter::once("__bootstrap"))
                .chain(tail.iter().copied())
                .map(str::to_owned)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            parse(&a(&["probe", "--format", "axis-bootstrap-v1"])),
            Ok(Command::Probe)
        );
        assert!(parse(&a(&["probe", "--format", "axis-bootstrap-v1", "extra"])).is_err());
        let wrong_os = if current_target_os() == "TARGET_OS_LINUX" {
            TargetOs::Macos
        } else {
            TargetOs::Linux
        };
        assert_eq!(
            install(wrong_os, TargetArch::X8664, UpdateChannel::Stable),
            Err(Error::TargetMismatch)
        );
        assert!(parse(&a(&[
            "install",
            "--target-os",
            "linux",
            "--target-arch",
            "TARGET_ARCH_X86_64",
            "--channel",
            "UPDATE_CHANNEL_STABLE"
        ]))
        .is_err());
    }
    #[test]
    fn ownership_marker_is_closed_and_not_authority_by_shape() {
        let valid = vec![
            "axis".to_owned(),
            "server".to_owned(),
            "--axis-bootstrap-owned=0123456789abcdef0123456789abcdef:7".to_owned(),
        ];
        assert_eq!(
            parse_owned_marker(&valid).unwrap(),
            Some(OwnedMarker {
                transaction_id: "0123456789abcdef0123456789abcdef".to_owned(),
                ownership_epoch: 7,
            })
        );
        for args in [
            vec!["axis", "server", "--axis-bootstrap-owned=bad:7"],
            vec![
                "axis",
                "server",
                "--axis-bootstrap-owned=0123456789abcdef0123456789abcdef:0",
            ],
            vec![
                "axis",
                "client",
                "--axis-bootstrap-owned=0123456789abcdef0123456789abcdef:7",
            ],
            vec![
                "axis",
                "server",
                "--axis-bootstrap-owned=0123456789abcdef0123456789abcdef:7",
                "--axis-bootstrap-owned=0123456789abcdef0123456789abcdef:7",
            ],
        ] {
            assert!(
                parse_owned_marker(&args.into_iter().map(str::to_owned).collect::<Vec<_>>())
                    .is_err()
            );
        }
    }

    #[test]
    fn framing_is_bounded_and_exact() {
        assert_eq!(
            read_len(&mut &0_u32.to_be_bytes()[..], MAX_ENVELOPE).unwrap_err() as i32,
            11
        );
        assert_eq!(
            read_len(&mut &(MAX_ENVELOPE + 1).to_be_bytes()[..], MAX_ENVELOPE).unwrap_err() as i32,
            11
        );
        assert!(require_eof(&mut &[][..]).is_ok());
        assert!(require_eof(&mut &[1][..]).is_err());
        let mut short = &[0, 0, 0, 2, 1][..];
        assert!(read_block(&mut short, 4).is_err());
    }
}
