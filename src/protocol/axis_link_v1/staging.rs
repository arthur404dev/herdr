//! Private opaque staging for bounded Axis Link blobs.

use std::collections::BTreeMap;
use std::path::Path;

#[cfg(target_os = "linux")]
use std::cell::Cell;
#[cfg(target_os = "linux")]
use std::ffi::{CStr, CString, OsString};
#[cfg(target_os = "linux")]
use std::fs::{self, File};
#[cfg(target_os = "linux")]
use std::io::{Seek, SeekFrom, Write};
#[cfg(target_os = "linux")]
use std::os::fd::{AsRawFd, FromRawFd};
#[cfg(target_os = "linux")]
use std::os::unix::ffi::{OsStrExt, OsStringExt};
#[cfg(target_os = "linux")]
use std::path::{Component, PathBuf};
#[cfg(target_os = "linux")]
use std::sync::atomic::{AtomicU64, Ordering};
#[cfg(target_os = "linux")]
use std::time::{SystemTime, UNIX_EPOCH};

#[cfg(any(target_os = "linux", target_os = "macos"))]
use sha2::{Digest, Sha256};

#[cfg(all(test, target_os = "linux"))]
const META_PREFIX: &str = ".axis-stage-meta-";
#[cfg(any(target_os = "linux", target_os = "macos"))]
const FINAL_PREFIX: &str = "axis-object-";
#[cfg(target_os = "macos")]
const STAGE_PREFIX: &str = ".axis-stage-";
#[cfg(any(target_os = "linux", target_os = "macos"))]
const GC_MAX_ENTRIES: usize = 1_024;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StagingError {
    InvalidRoot,
    UnsafeRoot,
    Unsupported,
    InvalidObject,
    AlreadyExists,
    NotFound,
    Io,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FinalizedObject {
    pub object_id: String,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct GcReport {
    pub inspected: usize,
    pub removed_objects: usize,
    pub removed_metadata: usize,
    pub preserved_unsafe: usize,
}

pub trait StreamStorage: Send {
    fn create(&mut self, created_ms: u64) -> Result<String, StagingError>;
    fn write(&mut self, object_id: &str, bytes: &[u8]) -> Result<(), StagingError>;
    fn finalize(&mut self, object_id: &str, durable: bool)
        -> Result<FinalizedObject, StagingError>;
    fn abort(&mut self, object_id: &str) -> Result<(), StagingError>;
    fn export_path(&mut self, object_id: &str) -> Result<std::path::PathBuf, StagingError>;
    fn delete_finalized(&mut self, object_id: &str) -> Result<(), StagingError>;
    fn startup_gc(&mut self, now_ms: u64) -> Result<GcReport, StagingError>;
}

pub struct UnavailableStreamStorage;
impl StreamStorage for UnavailableStreamStorage {
    fn create(&mut self, _: u64) -> Result<String, StagingError> {
        Err(StagingError::UnsafeRoot)
    }
    fn write(&mut self, _: &str, _: &[u8]) -> Result<(), StagingError> {
        Err(StagingError::UnsafeRoot)
    }
    fn finalize(&mut self, _: &str, _: bool) -> Result<FinalizedObject, StagingError> {
        Err(StagingError::UnsafeRoot)
    }
    fn abort(&mut self, _: &str) -> Result<(), StagingError> {
        Err(StagingError::UnsafeRoot)
    }
    fn export_path(&mut self, _: &str) -> Result<std::path::PathBuf, StagingError> {
        Err(StagingError::UnsafeRoot)
    }
    fn delete_finalized(&mut self, _: &str) -> Result<(), StagingError> {
        Err(StagingError::UnsafeRoot)
    }
    fn startup_gc(&mut self, _: u64) -> Result<GcReport, StagingError> {
        Err(StagingError::UnsafeRoot)
    }
}

#[derive(Default)]
pub struct MemoryStreamStorage {
    open: BTreeMap<String, Vec<u8>>,
    finalized: BTreeMap<String, Vec<u8>>,
    next: u64,
}
impl MemoryStreamStorage {
    pub fn bytes(&self, object_id: &str) -> Option<&[u8]> {
        self.open
            .get(object_id)
            .or_else(|| self.finalized.get(object_id))
            .map(Vec::as_slice)
    }
    pub fn open_count(&self) -> usize {
        self.open.len()
    }
}
impl StreamStorage for MemoryStreamStorage {
    fn create(&mut self, _: u64) -> Result<String, StagingError> {
        self.next = self.next.checked_add(1).ok_or(StagingError::Io)?;
        let id = format!("{:064x}", self.next);
        self.open.insert(id.clone(), Vec::new());
        Ok(id)
    }
    fn write(&mut self, object_id: &str, bytes: &[u8]) -> Result<(), StagingError> {
        self.open
            .get_mut(object_id)
            .ok_or(StagingError::NotFound)?
            .extend_from_slice(bytes);
        Ok(())
    }
    fn finalize(&mut self, object_id: &str, _: bool) -> Result<FinalizedObject, StagingError> {
        let bytes = self.open.remove(object_id).ok_or(StagingError::NotFound)?;
        if self.finalized.contains_key(object_id) {
            self.open.insert(object_id.to_owned(), bytes);
            return Err(StagingError::AlreadyExists);
        }
        self.finalized.insert(object_id.to_owned(), bytes);
        Ok(FinalizedObject {
            object_id: object_id.to_owned(),
        })
    }
    fn abort(&mut self, object_id: &str) -> Result<(), StagingError> {
        self.open
            .remove(object_id)
            .map(|_| ())
            .ok_or(StagingError::NotFound)
    }
    fn export_path(&mut self, _: &str) -> Result<std::path::PathBuf, StagingError> {
        Err(StagingError::Unsupported)
    }
    fn delete_finalized(&mut self, object_id: &str) -> Result<(), StagingError> {
        self.finalized
            .remove(object_id)
            .map(|_| ())
            .ok_or(StagingError::NotFound)
    }
    fn startup_gc(&mut self, _: u64) -> Result<GcReport, StagingError> {
        Ok(GcReport::default())
    }
}

#[cfg(target_os = "linux")]
struct OpenObject {
    file: File,
    candidate_name: Option<String>,
}

/// Linux payloads are anonymous `O_TMPFILE` inodes anchored to the retained
/// root descriptor. Only a fully written and synced inode receives a name.
#[cfg(target_os = "linux")]
pub struct FileStreamStorage {
    root_path: PathBuf,
    root: File,
    root_replaced: Cell<bool>,
    open: BTreeMap<String, OpenObject>,
}

#[cfg(target_os = "linux")]
impl FileStreamStorage {
    pub fn open(root_path: impl AsRef<Path>) -> Result<Self, StagingError> {
        let root_path = root_path.as_ref();
        if !root_path.is_absolute() {
            return Err(StagingError::InvalidRoot);
        }
        let root = open_root(root_path)?;
        verify_root_file(&root)?;
        let mut storage = Self {
            root_path: root_path.to_owned(),
            root,
            root_replaced: Cell::new(false),
            open: BTreeMap::new(),
        };
        storage.startup_gc(unix_time_ms())?;
        Ok(storage)
    }

    pub fn root_path(&self) -> &Path {
        &self.root_path
    }

    pub fn root_replaced_detected(&self) -> bool {
        self.root_replaced.get()
    }

    fn audit_root_replacement(&self) {
        use std::os::unix::fs::MetadataExt;

        let retained = self.root.metadata();
        let current = fs::symlink_metadata(&self.root_path);
        if !matches!((retained, current), (Ok(retained), Ok(current)) if retained.dev() == current.dev() && retained.ino() == current.ino())
        {
            self.root_replaced.set(true);
        }
    }
}

#[cfg(target_os = "linux")]
impl StreamStorage for FileStreamStorage {
    fn create(&mut self, _: u64) -> Result<String, StagingError> {
        self.audit_root_replacement();
        for _ in 0..32 {
            let id = opaque_id();
            if self.open.contains_key(&id) {
                continue;
            }
            let file = open_anonymous_payload(&self.root)?;
            verify_payload(&file, true)?;
            self.open.insert(
                id.clone(),
                OpenObject {
                    file,
                    candidate_name: None,
                },
            );
            return Ok(id);
        }
        Err(StagingError::AlreadyExists)
    }

    fn write(&mut self, object_id: &str, bytes: &[u8]) -> Result<(), StagingError> {
        validate_opaque_id(object_id)?;
        self.audit_root_replacement();
        let object = self.open.get_mut(object_id).ok_or(StagingError::NotFound)?;
        if object.candidate_name.is_some() {
            return Err(StagingError::InvalidObject);
        }
        verify_payload(&object.file, true)?;
        let original_len = object.file.metadata().map_err(|_| StagingError::Io)?.len();
        object
            .file
            .seek(SeekFrom::End(0))
            .map_err(|_| StagingError::Io)?;
        if let Err(error) = write_bytes(&mut object.file, bytes) {
            let _ = object.file.set_len(original_len);
            let _ = object.file.seek(SeekFrom::End(0));
            return Err(error);
        }
        verify_payload(&object.file, true)
    }

    fn finalize(
        &mut self,
        object_id: &str,
        durable: bool,
    ) -> Result<FinalizedObject, StagingError> {
        validate_opaque_id(object_id)?;
        self.audit_root_replacement();
        let object = self.open.get_mut(object_id).ok_or(StagingError::NotFound)?;
        object.file.flush().map_err(|_| StagingError::Io)?;
        object.file.sync_all().map_err(|_| StagingError::Io)?;
        verify_payload(&object.file, false)?;
        #[cfg(test)]
        run_race_hook(RacePoint::PayloadVerified);

        if let Some(name) = object.candidate_name.take() {
            if verify_named_inode(&self.root, &name, &object.file).is_ok() {
                if durable {
                    self.root.sync_all().map_err(|_| StagingError::Io)?;
                }
                self.open.remove(object_id);
                return Ok(FinalizedObject {
                    object_id: final_object_id(&name)?,
                });
            }
        }

        for _ in 0..32 {
            let final_id = opaque_id();
            let final_name = format!("{FINAL_PREFIX}{final_id}");
            #[cfg(test)]
            run_race_hook(RacePoint::BeforeFinalLink(final_name.clone()));
            match link_anonymous_payload(&self.root, &object.file, &final_name) {
                Ok(()) => {}
                Err(StagingError::AlreadyExists) => continue,
                Err(error) => return Err(error),
            }
            object.candidate_name = Some(final_name.clone());
            #[cfg(test)]
            run_race_hook(RacePoint::BeforeFinalVerify(final_name.clone()));
            if verify_named_inode(&self.root, &final_name, &object.file).is_err() {
                return Err(StagingError::InvalidObject);
            }
            if durable {
                self.root.sync_all().map_err(|_| StagingError::Io)?;
            }
            self.open.remove(object_id);
            return Ok(FinalizedObject {
                object_id: final_id,
            });
        }
        Err(StagingError::AlreadyExists)
    }

    fn abort(&mut self, object_id: &str) -> Result<(), StagingError> {
        validate_opaque_id(object_id)?;
        self.audit_root_replacement();
        self.open
            .remove(object_id)
            .map(|_| ())
            .ok_or(StagingError::NotFound)
    }

    fn export_path(&mut self, object_id: &str) -> Result<PathBuf, StagingError> {
        validate_opaque_id(object_id)?;
        self.audit_root_replacement();
        if self.root_replaced.get() {
            return Err(StagingError::UnsafeRoot);
        }
        verify_root_file(&self.root)?;
        let name = format!("{FINAL_PREFIX}{object_id}");
        let file = openat_file(&self.root, &name).map_err(|_| StagingError::NotFound)?;
        verify_payload(&file, false)?;
        let current =
            fs::symlink_metadata(&self.root_path).map_err(|_| StagingError::UnsafeRoot)?;
        let retained = self.root.metadata().map_err(|_| StagingError::Io)?;
        use std::os::unix::fs::MetadataExt;
        if current.dev() != retained.dev() || current.ino() != retained.ino() {
            return Err(StagingError::UnsafeRoot);
        }
        Ok(self.root_path.join(name))
    }

    fn delete_finalized(&mut self, object_id: &str) -> Result<(), StagingError> {
        validate_opaque_id(object_id)?;
        self.audit_root_replacement();
        let name = format!("{FINAL_PREFIX}{object_id}");
        let file = openat_file(&self.root, &name).map_err(|_| StagingError::NotFound)?;
        verify_payload(&file, false)?;
        let name = component(&name).map_err(|_| StagingError::InvalidObject)?;
        if unsafe { libc::unlinkat(self.root.as_raw_fd(), name.as_ptr(), 0) } != 0 {
            return Err(StagingError::Io);
        }
        Ok(())
    }

    fn startup_gc(&mut self, _: u64) -> Result<GcReport, StagingError> {
        self.audit_root_replacement();
        let mut report = GcReport::default();
        for name in read_dir_names(&self.root)?.into_iter().take(GC_MAX_ENTRIES) {
            report.inspected += 1;
            let Some(name) = name.to_str() else {
                report.preserved_unsafe += 1;
                continue;
            };
            if let Some(object_id) = name.strip_prefix(FINAL_PREFIX) {
                if validate_opaque_id(object_id).is_ok() && self.delete_finalized(object_id).is_ok()
                {
                    report.removed_objects += 1;
                } else {
                    report.preserved_unsafe += 1;
                }
            } else {
                // Unknown and legacy metadata never select a payload for deletion.
                report.preserved_unsafe += 1;
            }
        }
        Ok(report)
    }
}

#[cfg(all(test, target_os = "linux"))]
#[derive(Clone, Debug, Eq, PartialEq)]
enum RacePoint {
    RootComponentOpen(String),
    PayloadVerified,
    BeforeFinalLink(String),
    BeforeFinalVerify(String),
}

#[cfg(all(test, target_os = "linux"))]
type RaceHook = Option<Box<dyn FnMut(&RacePoint)>>;

#[cfg(all(test, target_os = "linux"))]
thread_local! {
    static RACE_HOOK: std::cell::RefCell<RaceHook> = const { std::cell::RefCell::new(None) };
}

#[cfg(all(test, target_os = "linux"))]
fn set_race_hook(hook: impl FnMut(&RacePoint) + 'static) {
    RACE_HOOK.with(|slot| *slot.borrow_mut() = Some(Box::new(hook)));
}

#[cfg(all(test, target_os = "linux"))]
fn run_race_hook(point: RacePoint) {
    RACE_HOOK.with(|slot| {
        if let Some(hook) = slot.borrow_mut().as_mut() {
            hook(&point);
        }
    });
}

#[cfg(target_os = "linux")]
fn open_root(path: &Path) -> Result<File, StagingError> {
    if !path.is_absolute() {
        return Err(StagingError::InvalidRoot);
    }
    let root = c"/";
    let fd = unsafe {
        libc::openat(
            libc::AT_FDCWD,
            root.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return Err(StagingError::UnsafeRoot);
    }
    let mut current = unsafe { File::from_raw_fd(fd) };
    verify_directory_file(&current)?;
    for part in path.components() {
        let Component::Normal(part) = part else {
            if matches!(part, Component::RootDir | Component::CurDir) {
                continue;
            }
            return Err(StagingError::InvalidRoot);
        };
        let part = CString::new(part.as_bytes()).map_err(|_| StagingError::InvalidRoot)?;
        #[cfg(test)]
        run_race_hook(RacePoint::RootComponentOpen(
            part.to_string_lossy().into_owned(),
        ));
        let mut next = openat_directory(&current, &part);
        if next
            .as_ref()
            .is_err_and(|error| error.raw_os_error() == Some(libc::ENOENT))
        {
            let result = unsafe { libc::mkdirat(current.as_raw_fd(), part.as_ptr(), 0o700) };
            if result != 0 && std::io::Error::last_os_error().raw_os_error() != Some(libc::EEXIST) {
                return Err(StagingError::Io);
            }
            #[cfg(test)]
            run_race_hook(RacePoint::RootComponentOpen(
                part.to_string_lossy().into_owned(),
            ));
            next = openat_directory(&current, &part);
        }
        current = next.map_err(|_| StagingError::UnsafeRoot)?;
        verify_directory_file(&current)?;
    }
    Ok(current)
}

#[cfg(target_os = "linux")]
fn openat_directory(parent: &File, name: &CStr) -> std::io::Result<File> {
    let fd = unsafe {
        libc::openat(
            parent.as_raw_fd(),
            name.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        Err(std::io::Error::last_os_error())
    } else {
        Ok(unsafe { File::from_raw_fd(fd) })
    }
}

#[cfg(target_os = "linux")]
fn open_anonymous_payload(root: &File) -> Result<File, StagingError> {
    let current = c".";
    let fd = unsafe {
        libc::openat(
            root.as_raw_fd(),
            current.as_ptr(),
            libc::O_TMPFILE | libc::O_RDWR | libc::O_CLOEXEC,
            0o600,
        )
    };
    if fd < 0 {
        return Err(StagingError::Unsupported);
    }
    Ok(unsafe { File::from_raw_fd(fd) })
}

#[cfg(target_os = "linux")]
fn openat_file(root: &File, name: &str) -> std::io::Result<File> {
    let name = component(name)?;
    let fd = unsafe {
        libc::openat(
            root.as_raw_fd(),
            name.as_ptr(),
            libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            0,
        )
    };
    if fd < 0 {
        Err(std::io::Error::last_os_error())
    } else {
        Ok(unsafe { File::from_raw_fd(fd) })
    }
}

#[cfg(target_os = "linux")]
fn link_anonymous_payload(root: &File, payload: &File, name: &str) -> Result<(), StagingError> {
    let name = component(name).map_err(|_| StagingError::InvalidObject)?;
    let result = unsafe {
        libc::linkat(
            payload.as_raw_fd(),
            c"".as_ptr(),
            root.as_raw_fd(),
            name.as_ptr(),
            libc::AT_EMPTY_PATH,
        )
    };
    if result == 0 {
        Ok(())
    } else {
        Err(map_create_error(std::io::Error::last_os_error()))
    }
}

#[cfg(target_os = "linux")]
fn verify_directory_file(directory: &File) -> Result<(), StagingError> {
    directory
        .metadata()
        .map_err(|_| StagingError::Io)?
        .is_dir()
        .then_some(())
        .ok_or(StagingError::UnsafeRoot)
}

#[cfg(target_os = "linux")]
fn verify_payload(file: &File, require_anonymous: bool) -> Result<(), StagingError> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    let metadata = file.metadata().map_err(|_| StagingError::Io)?;
    if !metadata.is_file()
        || metadata.uid() != unsafe { libc::geteuid() }
        || metadata.permissions().mode() & 0o777 != 0o600
        || (require_anonymous && metadata.nlink() != 0)
    {
        return Err(StagingError::InvalidObject);
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn verify_root_file(root: &File) -> Result<(), StagingError> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    let metadata = root.metadata().map_err(|_| StagingError::Io)?;
    if !metadata.is_dir()
        || metadata.uid() != unsafe { libc::geteuid() }
        || metadata.permissions().mode() & 0o777 != 0o700
    {
        return Err(StagingError::UnsafeRoot);
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn verify_named_inode(root: &File, name: &str, retained: &File) -> Result<(), StagingError> {
    use std::os::unix::fs::MetadataExt;

    verify_payload(retained, false)?;
    let current = openat_file(root, name).map_err(|_| StagingError::InvalidObject)?;
    verify_payload(&current, false)?;
    let current = current.metadata().map_err(|_| StagingError::Io)?;
    let retained = retained.metadata().map_err(|_| StagingError::Io)?;
    if current.dev() == retained.dev() && current.ino() == retained.ino() {
        Ok(())
    } else {
        Err(StagingError::InvalidObject)
    }
}

#[cfg(target_os = "linux")]
fn component(name: &str) -> std::io::Result<CString> {
    if name.is_empty() || name.as_bytes().contains(&b'/') {
        return Err(std::io::Error::from(std::io::ErrorKind::InvalidInput));
    }
    CString::new(name).map_err(|_| std::io::Error::from(std::io::ErrorKind::InvalidInput))
}

#[cfg(target_os = "linux")]
fn read_dir_names(root: &File) -> Result<Vec<OsString>, StagingError> {
    let current = c".";
    let fd = unsafe {
        libc::openat(
            root.as_raw_fd(),
            current.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            0,
        )
    };
    if fd < 0 {
        return Err(StagingError::Io);
    }
    let directory = unsafe { libc::fdopendir(fd) };
    if directory.is_null() {
        unsafe { libc::close(fd) };
        return Err(StagingError::Io);
    }
    let mut names = Vec::new();
    loop {
        let entry = unsafe { libc::readdir(directory) };
        if entry.is_null() {
            break;
        }
        let bytes = unsafe { CStr::from_ptr((*entry).d_name.as_ptr()) }.to_bytes();
        if bytes != b"." && bytes != b".." {
            names.push(OsString::from_vec(bytes.to_vec()));
        }
    }
    unsafe { libc::closedir(directory) };
    Ok(names)
}

#[cfg(target_os = "linux")]
fn write_bytes(writer: &mut File, mut bytes: &[u8]) -> Result<(), StagingError> {
    while !bytes.is_empty() {
        match writer.write(bytes) {
            Ok(0) => return Err(StagingError::Io),
            Ok(written) => bytes = &bytes[written..],
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => return Err(StagingError::Io),
        }
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn validate_opaque_id(id: &str) -> Result<(), StagingError> {
    if id.len() == 64
        && id
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
    {
        Ok(())
    } else {
        Err(StagingError::InvalidObject)
    }
}

#[cfg(target_os = "linux")]
fn final_object_id(name: &str) -> Result<String, StagingError> {
    let id = name
        .strip_prefix(FINAL_PREFIX)
        .ok_or(StagingError::InvalidObject)?;
    validate_opaque_id(id)?;
    Ok(id.to_owned())
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn map_create_error(error: std::io::Error) -> StagingError {
    if error.kind() == std::io::ErrorKind::AlreadyExists {
        StagingError::AlreadyExists
    } else {
        StagingError::Io
    }
}

#[cfg(target_os = "linux")]
fn unix_time_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .try_into()
        .unwrap_or(u64::MAX)
}

#[cfg(target_os = "linux")]
static OBJECT_COUNTER: AtomicU64 = AtomicU64::new(0);
#[cfg(target_os = "linux")]
fn opaque_id() -> String {
    let counter = OBJECT_COUNTER.fetch_add(1, Ordering::Relaxed);
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let digest = Sha256::new()
        .chain_update(std::process::id().to_le_bytes())
        .chain_update(counter.to_le_bytes())
        .chain_update(now.to_le_bytes())
        .finalize();
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[cfg(target_os = "macos")]
struct MacOpenObject {
    file: std::fs::File,
    stage_name: String,
}

/// macOS uses receiver-named, create-new private files because `O_TMPFILE` is
/// unavailable. Every operation remains anchored to retained descriptors and
/// verifies the exact inode before changing a directory entry.
#[cfg(target_os = "macos")]
pub struct FileStreamStorage {
    root_path: std::path::PathBuf,
    root: std::fs::File,
    root_identity: (u64, u64),
    open: BTreeMap<String, MacOpenObject>,
}

#[cfg(target_os = "macos")]
impl FileStreamStorage {
    pub fn open(root_path: impl AsRef<Path>) -> Result<Self, StagingError> {
        use std::os::unix::fs::MetadataExt;

        let root_path = root_path.as_ref();
        if !root_path.is_absolute() {
            return Err(StagingError::InvalidRoot);
        }
        let root = mac_open_root(root_path)?;
        mac_verify_root(&root)?;
        let metadata = root.metadata().map_err(|_| StagingError::Io)?;
        let mut storage = Self {
            root_path: root_path.to_owned(),
            root,
            root_identity: (metadata.dev(), metadata.ino()),
            open: BTreeMap::new(),
        };
        storage.startup_gc(mac_unix_time_ms())?;
        Ok(storage)
    }

    pub fn root_path(&self) -> &Path {
        &self.root_path
    }

    fn unchanged_root(&self) -> Result<(), StagingError> {
        use std::os::unix::fs::MetadataExt;

        mac_verify_root(&self.root)?;
        let current =
            std::fs::symlink_metadata(&self.root_path).map_err(|_| StagingError::UnsafeRoot)?;
        if current.file_type().is_symlink() || (current.dev(), current.ino()) != self.root_identity
        {
            return Err(StagingError::UnsafeRoot);
        }
        Ok(())
    }
}

#[cfg(target_os = "macos")]
impl StreamStorage for FileStreamStorage {
    fn create(&mut self, _: u64) -> Result<String, StagingError> {
        self.unchanged_root()?;
        for _ in 0..32 {
            let id = mac_opaque_id();
            if self.open.contains_key(&id) {
                continue;
            }
            let stage_name = format!("{STAGE_PREFIX}{id}");
            match mac_create_file(&self.root, &stage_name) {
                Ok(file) => {
                    mac_verify_payload(&file)?;
                    self.open
                        .insert(id.clone(), MacOpenObject { file, stage_name });
                    return Ok(id);
                }
                Err(StagingError::AlreadyExists) => continue,
                Err(error) => return Err(error),
            }
        }
        Err(StagingError::AlreadyExists)
    }

    fn write(&mut self, object_id: &str, bytes: &[u8]) -> Result<(), StagingError> {
        use std::io::{Seek, SeekFrom, Write};

        mac_validate_id(object_id)?;
        self.unchanged_root()?;
        let object = self.open.get_mut(object_id).ok_or(StagingError::NotFound)?;
        mac_verify_named(&self.root, &object.stage_name, &object.file)?;
        let original_len = object.file.metadata().map_err(|_| StagingError::Io)?.len();
        original_len
            .checked_add(bytes.len() as u64)
            .ok_or(StagingError::Io)?;
        object
            .file
            .seek(SeekFrom::End(0))
            .map_err(|_| StagingError::Io)?;
        if let Err(_) = object.file.write_all(bytes) {
            let _ = object.file.set_len(original_len);
            return Err(StagingError::Io);
        }
        mac_verify_named(&self.root, &object.stage_name, &object.file)
    }

    fn finalize(
        &mut self,
        object_id: &str,
        durable: bool,
    ) -> Result<FinalizedObject, StagingError> {
        use std::io::Write;

        mac_validate_id(object_id)?;
        self.unchanged_root()?;
        let object = self.open.get_mut(object_id).ok_or(StagingError::NotFound)?;
        object.file.flush().map_err(|_| StagingError::Io)?;
        object.file.sync_all().map_err(|_| StagingError::Io)?;
        mac_verify_named(&self.root, &object.stage_name, &object.file)?;
        for _ in 0..32 {
            let final_id = mac_opaque_id();
            let final_name = format!("{FINAL_PREFIX}{final_id}");
            match mac_link(&self.root, &object.stage_name, &final_name) {
                Ok(()) => {}
                Err(StagingError::AlreadyExists) => continue,
                Err(error) => return Err(error),
            }
            if mac_verify_named(&self.root, &final_name, &object.file).is_err() {
                let _ = mac_unlink_exact(&self.root, &final_name, &object.file);
                return Err(StagingError::InvalidObject);
            }
            if let Err(error) = mac_unlink_exact(&self.root, &object.stage_name, &object.file) {
                let _ = mac_unlink_exact(&self.root, &final_name, &object.file);
                return Err(error);
            }
            if durable {
                self.root.sync_all().map_err(|_| StagingError::Io)?;
            }
            self.open.remove(object_id);
            return Ok(FinalizedObject {
                object_id: final_id,
            });
        }
        Err(StagingError::AlreadyExists)
    }

    fn abort(&mut self, object_id: &str) -> Result<(), StagingError> {
        mac_validate_id(object_id)?;
        self.unchanged_root()?;
        let object = self.open.get(object_id).ok_or(StagingError::NotFound)?;
        mac_unlink_exact(&self.root, &object.stage_name, &object.file)?;
        self.open.remove(object_id);
        Ok(())
    }

    fn export_path(&mut self, object_id: &str) -> Result<std::path::PathBuf, StagingError> {
        mac_validate_id(object_id)?;
        self.unchanged_root()?;
        let name = format!("{FINAL_PREFIX}{object_id}");
        let file = mac_open_file(&self.root, &name).map_err(|_| StagingError::NotFound)?;
        mac_verify_payload(&file)?;
        self.unchanged_root()?;
        Ok(self.root_path.join(name))
    }

    fn delete_finalized(&mut self, object_id: &str) -> Result<(), StagingError> {
        mac_validate_id(object_id)?;
        self.unchanged_root()?;
        let name = format!("{FINAL_PREFIX}{object_id}");
        let file = mac_open_file(&self.root, &name).map_err(|_| StagingError::NotFound)?;
        mac_unlink_exact(&self.root, &name, &file)
    }

    fn startup_gc(&mut self, _: u64) -> Result<GcReport, StagingError> {
        self.unchanged_root()?;
        let mut report = GcReport::default();
        for name in mac_read_dir_names(&self.root)?
            .into_iter()
            .take(GC_MAX_ENTRIES)
        {
            report.inspected += 1;
            let Some(name) = name.to_str().map(str::to_owned) else {
                report.preserved_unsafe += 1;
                continue;
            };
            let id = name
                .strip_prefix(STAGE_PREFIX)
                .or_else(|| name.strip_prefix(FINAL_PREFIX));
            let Some(id) = id else {
                report.preserved_unsafe += 1;
                continue;
            };
            if mac_validate_id(id).is_err() {
                report.preserved_unsafe += 1;
                continue;
            }
            let Ok(file) = mac_open_file(&self.root, &name) else {
                report.preserved_unsafe += 1;
                continue;
            };
            if mac_unlink_exact(&self.root, &name, &file).is_ok() {
                if name.starts_with(STAGE_PREFIX) {
                    report.removed_metadata += 1;
                } else {
                    report.removed_objects += 1;
                }
            } else {
                report.preserved_unsafe += 1;
            }
        }
        Ok(report)
    }
}

#[cfg(target_os = "macos")]
fn mac_open_root(path: &Path) -> Result<std::fs::File, StagingError> {
    use std::os::fd::{AsRawFd, FromRawFd};
    use std::os::unix::ffi::OsStrExt;
    use std::path::Component;

    let fd = unsafe {
        libc::open(
            c"/".as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return Err(StagingError::UnsafeRoot);
    }
    let mut current = unsafe { std::fs::File::from_raw_fd(fd) };
    for part in path.components() {
        let Component::Normal(part) = part else {
            if matches!(part, Component::RootDir | Component::CurDir) {
                continue;
            }
            return Err(StagingError::InvalidRoot);
        };
        let name =
            std::ffi::CString::new(part.as_bytes()).map_err(|_| StagingError::InvalidRoot)?;
        let mut next = mac_open_directory(&current, &name);
        if next
            .as_ref()
            .is_err_and(|error| error.raw_os_error() == Some(libc::ENOENT))
        {
            if unsafe { libc::mkdirat(current.as_raw_fd(), name.as_ptr(), 0o700) } != 0
                && std::io::Error::last_os_error().raw_os_error() != Some(libc::EEXIST)
            {
                return Err(StagingError::Io);
            }
            next = mac_open_directory(&current, &name);
        }
        current = next.map_err(|_| StagingError::UnsafeRoot)?;
        mac_verify_directory(&current)?;
    }
    Ok(current)
}

#[cfg(target_os = "macos")]
fn mac_open_directory(
    parent: &std::fs::File,
    name: &std::ffi::CStr,
) -> std::io::Result<std::fs::File> {
    use std::os::fd::{AsRawFd, FromRawFd};
    let fd = unsafe {
        libc::openat(
            parent.as_raw_fd(),
            name.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        Err(std::io::Error::last_os_error())
    } else {
        Ok(unsafe { std::fs::File::from_raw_fd(fd) })
    }
}

#[cfg(target_os = "macos")]
fn mac_component(name: &str) -> Result<std::ffi::CString, StagingError> {
    if name.is_empty() || name.as_bytes().contains(&b'/') {
        return Err(StagingError::InvalidObject);
    }
    std::ffi::CString::new(name).map_err(|_| StagingError::InvalidObject)
}

#[cfg(target_os = "macos")]
fn mac_create_file(root: &std::fs::File, name: &str) -> Result<std::fs::File, StagingError> {
    use std::os::fd::{AsRawFd, FromRawFd};
    let name = mac_component(name)?;
    let fd = unsafe {
        libc::openat(
            root.as_raw_fd(),
            name.as_ptr(),
            libc::O_RDWR | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            0o600,
        )
    };
    if fd < 0 {
        Err(map_create_error(std::io::Error::last_os_error()))
    } else {
        Ok(unsafe { std::fs::File::from_raw_fd(fd) })
    }
}

#[cfg(target_os = "macos")]
fn mac_open_file(root: &std::fs::File, name: &str) -> Result<std::fs::File, StagingError> {
    use std::os::fd::{AsRawFd, FromRawFd};
    let name = mac_component(name)?;
    let fd = unsafe {
        libc::openat(
            root.as_raw_fd(),
            name.as_ptr(),
            libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        Err(StagingError::NotFound)
    } else {
        Ok(unsafe { std::fs::File::from_raw_fd(fd) })
    }
}

#[cfg(target_os = "macos")]
fn mac_link(root: &std::fs::File, source: &str, destination: &str) -> Result<(), StagingError> {
    use std::os::fd::AsRawFd;
    let source = mac_component(source)?;
    let destination = mac_component(destination)?;
    if unsafe {
        libc::linkat(
            root.as_raw_fd(),
            source.as_ptr(),
            root.as_raw_fd(),
            destination.as_ptr(),
            0,
        )
    } == 0
    {
        Ok(())
    } else {
        Err(map_create_error(std::io::Error::last_os_error()))
    }
}

#[cfg(target_os = "macos")]
fn mac_unlink_exact(
    root: &std::fs::File,
    name: &str,
    retained: &std::fs::File,
) -> Result<(), StagingError> {
    use std::os::fd::AsRawFd;
    mac_verify_named(root, name, retained)?;
    let name = mac_component(name)?;
    if unsafe { libc::unlinkat(root.as_raw_fd(), name.as_ptr(), 0) } == 0 {
        Ok(())
    } else {
        Err(StagingError::Io)
    }
}

#[cfg(target_os = "macos")]
fn mac_read_dir_names(root: &std::fs::File) -> Result<Vec<std::ffi::OsString>, StagingError> {
    use std::os::fd::AsRawFd;
    use std::os::unix::ffi::OsStringExt;

    let fd = unsafe {
        libc::openat(
            root.as_raw_fd(),
            c".".as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return Err(StagingError::Io);
    }
    let directory = unsafe { libc::fdopendir(fd) };
    if directory.is_null() {
        unsafe { libc::close(fd) };
        return Err(StagingError::Io);
    }
    let mut names = Vec::new();
    loop {
        let entry = unsafe { libc::readdir(directory) };
        if entry.is_null() {
            break;
        }
        let bytes = unsafe { std::ffi::CStr::from_ptr((*entry).d_name.as_ptr()) }.to_bytes();
        if bytes != b"." && bytes != b".." {
            names.push(std::ffi::OsString::from_vec(bytes.to_vec()));
        }
    }
    unsafe { libc::closedir(directory) };
    Ok(names)
}

#[cfg(target_os = "macos")]
fn mac_verify_directory(root: &std::fs::File) -> Result<(), StagingError> {
    root.metadata()
        .map_err(|_| StagingError::Io)?
        .is_dir()
        .then_some(())
        .ok_or(StagingError::UnsafeRoot)
}

#[cfg(target_os = "macos")]
fn mac_verify_root(root: &std::fs::File) -> Result<(), StagingError> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let metadata = root.metadata().map_err(|_| StagingError::Io)?;
    if metadata.is_dir()
        && metadata.uid() == unsafe { libc::geteuid() }
        && metadata.permissions().mode() & 0o777 == 0o700
    {
        Ok(())
    } else {
        Err(StagingError::UnsafeRoot)
    }
}

#[cfg(target_os = "macos")]
fn mac_verify_payload(file: &std::fs::File) -> Result<(), StagingError> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let metadata = file.metadata().map_err(|_| StagingError::Io)?;
    if metadata.is_file()
        && metadata.uid() == unsafe { libc::geteuid() }
        && metadata.permissions().mode() & 0o777 == 0o600
    {
        Ok(())
    } else {
        Err(StagingError::InvalidObject)
    }
}

#[cfg(target_os = "macos")]
fn mac_verify_named(
    root: &std::fs::File,
    name: &str,
    retained: &std::fs::File,
) -> Result<(), StagingError> {
    use std::os::unix::fs::MetadataExt;
    mac_verify_payload(retained)?;
    let current = mac_open_file(root, name).map_err(|_| StagingError::InvalidObject)?;
    mac_verify_payload(&current)?;
    let current = current.metadata().map_err(|_| StagingError::Io)?;
    let retained = retained.metadata().map_err(|_| StagingError::Io)?;
    if (current.dev(), current.ino()) == (retained.dev(), retained.ino()) {
        Ok(())
    } else {
        Err(StagingError::InvalidObject)
    }
}

#[cfg(target_os = "macos")]
fn mac_validate_id(id: &str) -> Result<(), StagingError> {
    if id.len() == 64
        && id
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
    {
        Ok(())
    } else {
        Err(StagingError::InvalidObject)
    }
}

#[cfg(target_os = "macos")]
fn mac_opaque_id() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let digest = Sha256::new()
        .chain_update(std::process::id().to_le_bytes())
        .chain_update(COUNTER.fetch_add(1, Ordering::Relaxed).to_le_bytes())
        .chain_update(
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
                .to_le_bytes(),
        )
        .finalize();
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[cfg(target_os = "macos")]
fn mac_unix_time_ms() -> u64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .try_into()
        .unwrap_or(u64::MAX)
}

/// Other platforms stay unavailable until equivalent identity guarantees exist.
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub struct FileStreamStorage;

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
impl FileStreamStorage {
    pub fn open(_: impl AsRef<Path>) -> Result<Self, StagingError> {
        Err(StagingError::Unsupported)
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
impl StreamStorage for FileStreamStorage {
    fn create(&mut self, _: u64) -> Result<String, StagingError> {
        Err(StagingError::Unsupported)
    }
    fn write(&mut self, _: &str, _: &[u8]) -> Result<(), StagingError> {
        Err(StagingError::Unsupported)
    }
    fn finalize(&mut self, _: &str, _: bool) -> Result<FinalizedObject, StagingError> {
        Err(StagingError::Unsupported)
    }
    fn abort(&mut self, _: &str) -> Result<(), StagingError> {
        Err(StagingError::Unsupported)
    }
    fn export_path(&mut self, _: &str) -> Result<std::path::PathBuf, StagingError> {
        Err(StagingError::Unsupported)
    }
    fn delete_finalized(&mut self, _: &str) -> Result<(), StagingError> {
        Err(StagingError::Unsupported)
    }
    fn startup_gc(&mut self, _: u64) -> Result<GcReport, StagingError> {
        Err(StagingError::Unsupported)
    }
}

#[cfg(all(test, target_os = "macos"))]
mod macos_tests {
    use super::*;
    use std::os::unix::fs::{symlink, MetadataExt, PermissionsExt};

    fn root(label: &str) -> std::path::PathBuf {
        let path =
            std::env::temp_dir().join(format!("axis-macos-stage-{label}-{}", mac_opaque_id()));
        std::fs::create_dir(&path).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        path
    }

    #[test]
    fn root_symlink_and_mode_fail_closed() {
        let bad = root("mode");
        std::fs::set_permissions(&bad, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(matches!(
            FileStreamStorage::open(&bad),
            Err(StagingError::UnsafeRoot)
        ));
        std::fs::remove_dir_all(bad).unwrap();

        let base = root("link-base");
        let target = root("link-target");
        let link = base.join("link");
        symlink(&target, &link).unwrap();
        assert!(matches!(
            FileStreamStorage::open(&link),
            Err(StagingError::UnsafeRoot)
        ));
        std::fs::remove_dir_all(base).unwrap();
        std::fs::remove_dir_all(target).unwrap();
    }

    #[test]
    fn final_identity_export_delete_and_traversal_are_exact() {
        let root = root("lifecycle");
        let mut storage = FileStreamStorage::open(&root).unwrap();
        let staged = storage.create(0).unwrap();
        let inode = storage.open[&staged].file.metadata().unwrap().ino();
        storage.write(&staged, b"png").unwrap();
        let finalized = storage.finalize(&staged, true).unwrap();
        let path = storage.export_path(&finalized.object_id).unwrap();
        assert_eq!(std::fs::symlink_metadata(&path).unwrap().ino(), inode);
        assert_eq!(std::fs::read(&path).unwrap(), b"png");
        for invalid in ["../escape", "/tmp/escape", &"A".repeat(64)] {
            assert_eq!(
                storage.export_path(invalid),
                Err(StagingError::InvalidObject)
            );
        }
        storage.delete_finalized(&finalized.object_id).unwrap();
        assert!(!path.exists());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn startup_gc_removes_only_exact_axis_names() {
        let root = root("gc");
        let stage = format!("{STAGE_PREFIX}{}", mac_opaque_id());
        let final_name = format!("{FINAL_PREFIX}{}", mac_opaque_id());
        std::fs::write(root.join(&stage), b"stage").unwrap();
        std::fs::write(root.join(&final_name), b"final").unwrap();
        std::fs::set_permissions(root.join(&stage), std::fs::Permissions::from_mode(0o600))
            .unwrap();
        std::fs::set_permissions(
            root.join(&final_name),
            std::fs::Permissions::from_mode(0o600),
        )
        .unwrap();
        std::fs::write(root.join("unrelated"), b"keep").unwrap();
        let _storage = FileStreamStorage::open(&root).unwrap();
        assert!(!root.join(stage).exists());
        assert!(!root.join(final_name).exists());
        assert_eq!(std::fs::read(root.join("unrelated")).unwrap(), b"keep");
        std::fs::remove_dir_all(root).unwrap();
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::os::unix::fs::{symlink, MetadataExt, PermissionsExt};
    use std::rc::Rc;

    fn root(label: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!("axis-stream-stage-{label}-{}", opaque_id()));
        fs::create_dir(&path).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        path
    }

    #[test]
    fn root_owner_mode_directory_and_symlink_checks_fail_closed() {
        let wrong_mode = root("mode");
        fs::set_permissions(&wrong_mode, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(matches!(
            FileStreamStorage::open(&wrong_mode),
            Err(StagingError::UnsafeRoot)
        ));
        fs::remove_dir_all(wrong_mode).unwrap();

        let base = root("link-base");
        let target = root("link-target");
        let link = base.join("link");
        symlink(&target, &link).unwrap();
        assert!(matches!(
            FileStreamStorage::open(&link),
            Err(StagingError::UnsafeRoot)
        ));
        fs::remove_dir_all(base).unwrap();
        fs::remove_dir_all(target).unwrap();
    }

    #[test]
    fn root_component_replacement_cannot_redirect_initialization() {
        let path = root("root-race");
        let moved = path.with_extension("retained");
        let replacement = root("root-race-replacement");
        let component = path.file_name().unwrap().to_string_lossy().into_owned();
        let hook_path = path.clone();
        let hook_moved = moved.clone();
        let hook_replacement = replacement.clone();
        let mut swapped = false;
        set_race_hook(move |point| {
            if !swapped && matches!(point, RacePoint::RootComponentOpen(name) if name == &component)
            {
                fs::rename(&hook_path, &hook_moved).unwrap();
                symlink(&hook_replacement, &hook_path).unwrap();
                swapped = true;
            }
        });
        assert!(matches!(
            FileStreamStorage::open(&path),
            Err(StagingError::UnsafeRoot)
        ));
        set_race_hook(|_| {});
        assert!(fs::read_dir(&replacement).unwrap().next().is_none());
        fs::remove_file(path).unwrap();
        fs::remove_dir_all(moved).unwrap();
        fs::remove_dir_all(replacement).unwrap();
    }

    #[test]
    fn create_has_no_source_name_and_abort_only_closes_anonymous_fd() {
        let root = root("anonymous-abort");
        let mut storage = FileStreamStorage::open(&root).unwrap();
        let id = storage.create(1).unwrap();
        storage.write(&id, b"partial").unwrap();
        assert!(fs::read_dir(&root).unwrap().next().is_none());
        let attacker = root.join(format!(".axis-stage-{id}"));
        fs::write(&attacker, b"attacker").unwrap();
        storage.abort(&id).unwrap();
        assert_eq!(fs::read(&attacker).unwrap(), b"attacker");
        assert_eq!(storage.abort(&id), Err(StagingError::NotFound));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn exact_retained_inode_is_linked_only_after_sync() {
        let root = root("exact-link");
        let mut storage = FileStreamStorage::open(&root).unwrap();
        let id = storage.create(1).unwrap();
        let inode = storage.open[&id].file.metadata().unwrap().ino();
        assert_eq!(storage.open[&id].file.metadata().unwrap().nlink(), 0);
        storage.write(&id, b"payload").unwrap();
        let finalized = storage.finalize(&id, true).unwrap();
        let path = root.join(format!("{FINAL_PREFIX}{}", finalized.object_id));
        assert_eq!(fs::read(&path).unwrap(), b"payload");
        assert_eq!(fs::symlink_metadata(path).unwrap().ino(), inode);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn startup_gc_removes_only_axis_finalized_objects() {
        let root = root("startup-gc");
        let mut storage = FileStreamStorage::open(&root).unwrap();
        let id = storage.create(1).unwrap();
        storage.write(&id, b"stale").unwrap();
        let finalized = storage.finalize(&id, false).unwrap();
        let finalized_path = root.join(format!("{FINAL_PREFIX}{}", finalized.object_id));
        let unrelated = root.join("unrelated");
        fs::write(&unrelated, b"preserve").unwrap();
        drop(storage);

        let storage = FileStreamStorage::open(&root).unwrap();
        assert!(!finalized_path.exists());
        assert_eq!(fs::read(&unrelated).unwrap(), b"preserve");
        drop(storage);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn root_replacement_cannot_redirect_anonymous_create_or_finalize() {
        let path = root("replacement");
        let moved = path.with_extension("original");
        let mut storage = FileStreamStorage::open(&path).unwrap();
        fs::rename(&path, &moved).unwrap();
        fs::create_dir(&path).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();

        let id = storage.create(1).unwrap();
        storage.write(&id, b"retained").unwrap();
        assert!(fs::read_dir(&moved).unwrap().next().is_none());
        let finalized = storage.finalize(&id, false).unwrap();
        assert!(storage.root_replaced_detected());
        assert_eq!(
            fs::read(moved.join(format!("{FINAL_PREFIX}{}", finalized.object_id))).unwrap(),
            b"retained"
        );
        assert!(fs::read_dir(&path).unwrap().next().is_none());
        fs::remove_dir_all(path).unwrap();
        fs::remove_dir_all(moved).unwrap();
    }

    #[test]
    fn post_validation_source_name_attack_cannot_change_linked_inode() {
        let root = root("source-race");
        let mut storage = FileStreamStorage::open(&root).unwrap();
        let id = storage.create(1).unwrap();
        storage.write(&id, b"intended").unwrap();
        let attacker = root.join(format!(".axis-stage-{id}"));
        let hook_attacker = attacker.clone();
        set_race_hook(move |point| {
            if matches!(point, RacePoint::PayloadVerified) && !hook_attacker.exists() {
                fs::write(&hook_attacker, b"attacker").unwrap();
            }
        });
        let finalized = storage.finalize(&id, false).unwrap();
        set_race_hook(|_| {});
        assert_eq!(
            fs::read(root.join(format!("{FINAL_PREFIX}{}", finalized.object_id))).unwrap(),
            b"intended"
        );
        assert_eq!(fs::read(attacker).unwrap(), b"attacker");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn destination_collision_retries_without_losing_retained_fd() {
        let root = root("collision");
        let mut storage = FileStreamStorage::open(&root).unwrap();
        let id = storage.create(1).unwrap();
        storage.write(&id, b"intended").unwrap();
        let collision = Rc::new(RefCell::new(None));
        let hook_collision = Rc::clone(&collision);
        let hook_root = root.clone();
        set_race_hook(move |point| {
            if let RacePoint::BeforeFinalLink(name) = point {
                if hook_collision.borrow().is_none() {
                    fs::write(hook_root.join(name), b"attacker").unwrap();
                    *hook_collision.borrow_mut() = Some(name.clone());
                }
            }
        });
        let finalized = storage.finalize(&id, false).unwrap();
        set_race_hook(|_| {});
        assert!(!storage.open.contains_key(&id));
        assert_ne!(
            collision.borrow().as_deref(),
            Some(format!("{FINAL_PREFIX}{}", finalized.object_id).as_str())
        );
        assert_eq!(
            fs::read(root.join(collision.borrow().as_ref().unwrap())).unwrap(),
            b"attacker"
        );
        assert_eq!(
            fs::read(root.join(format!("{FINAL_PREFIX}{}", finalized.object_id))).unwrap(),
            b"intended"
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn failed_final_identity_verification_preserves_fd_for_retry() {
        let root = root("verify-retry");
        let mut storage = FileStreamStorage::open(&root).unwrap();
        let id = storage.create(1).unwrap();
        storage.write(&id, b"intended").unwrap();
        let moved = root.join("moved-exact-link");
        let hook_root = root.clone();
        let hook_moved = moved.clone();
        let mut swapped = false;
        set_race_hook(move |point| {
            if !swapped {
                if let RacePoint::BeforeFinalVerify(name) = point {
                    fs::rename(hook_root.join(name), &hook_moved).unwrap();
                    fs::write(hook_root.join(name), b"attacker").unwrap();
                    swapped = true;
                }
            }
        });
        assert_eq!(
            storage.finalize(&id, false),
            Err(StagingError::InvalidObject)
        );
        assert!(storage.open.contains_key(&id));
        set_race_hook(|_| {});
        let finalized = storage.finalize(&id, false).unwrap();
        assert_eq!(
            fs::read(root.join(format!("{FINAL_PREFIX}{}", finalized.object_id))).unwrap(),
            b"intended"
        );
        assert_eq!(fs::read(moved).unwrap(), b"intended");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn crash_close_leaves_no_payload_name() {
        let root = root("crash-close");
        {
            let mut storage = FileStreamStorage::open(&root).unwrap();
            let id = storage.create(1).unwrap();
            storage.write(&id, b"partial").unwrap();
            assert!(fs::read_dir(&root).unwrap().next().is_none());
        }
        assert!(fs::read_dir(&root).unwrap().next().is_none());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn attacker_marker_never_authorizes_payload_deletion() {
        let root = root("marker");
        let mut storage = FileStreamStorage::open(&root).unwrap();
        let id = storage.create(1).unwrap();
        storage.write(&id, b"partial").unwrap();
        let marker = root.join(format!("{META_PREFIX}{id}"));
        fs::write(&marker, b"attacker-selected-payload").unwrap();
        storage.abort(&id).unwrap();
        assert_eq!(fs::read(&marker).unwrap(), b"attacker-selected-payload");
        let report = storage.startup_gc(u64::MAX).unwrap();
        assert_eq!(report.removed_objects, 0);
        assert_eq!(report.removed_metadata, 0);
        assert_eq!(fs::read(&marker).unwrap(), b"attacker-selected-payload");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn finalized_export_is_receiver_id_only_and_cleanup_is_exact() {
        let root = root("export");
        let mut storage = FileStreamStorage::open(&root).unwrap();
        let staged = storage.create(1).unwrap();
        storage.write(&staged, b"image").unwrap();
        let finalized = storage.finalize(&staged, true).unwrap();
        let path = storage.export_path(&finalized.object_id).unwrap();
        assert_eq!(path.parent(), Some(root.as_path()));
        assert_eq!(fs::read(&path).unwrap(), b"image");
        assert_eq!(
            fs::symlink_metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        for sender in ["../escape", "/tmp/escape", &"A".repeat(64)] {
            assert_eq!(
                storage.export_path(sender),
                Err(StagingError::InvalidObject)
            );
        }
        storage.delete_finalized(&finalized.object_id).unwrap();
        assert!(!path.exists());
        assert_eq!(
            storage.delete_finalized(&finalized.object_id),
            Err(StagingError::NotFound)
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn memory_storage_models_finalize_and_no_overwrite() {
        let mut storage = MemoryStreamStorage::default();
        let id = storage.create(0).unwrap();
        storage.write(&id, b"abc").unwrap();
        storage.finalize(&id, true).unwrap();
        assert_eq!(storage.bytes(&id), Some(b"abc".as_slice()));
        assert_eq!(storage.abort(&id), Err(StagingError::NotFound));
    }
}
