use std::fs;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

const STAGED_CLIPBOARD_IMAGE_MAX_AGE: Duration = Duration::from_secs(24 * 60 * 60);
static NEXT_STAGED_IMAGE: AtomicU64 = AtomicU64::new(1);

pub(crate) struct StagedClipboardImage {
    pub(crate) path: PathBuf,
    pub(crate) paste_text: String,
}

/// Materializes an Axis Link clipboard blob as a receiver-local image file.
///
/// Axis Link storage remains opaque; terminal applications receive the image-typed
/// path they need to recognize and open the pasted clipboard object.
pub(crate) fn materialize(
    client_id: u64,
    source: &Path,
    media_type: &str,
) -> io::Result<StagedClipboardImage> {
    let extension = image_extension(media_type).ok_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidInput, "unsupported clipboard image type")
    })?;
    let dir = ensure_staging_dir()?;
    cleanup_stale(&dir);

    for _ in 0..100 {
        let unique = NEXT_STAGED_IMAGE.fetch_add(1, Ordering::Relaxed);
        let path = dir.join(format!(
            "client-{client_id}-clipboard-{}-{unique}.{extension}",
            std::process::id()
        ));
        match materialize_one(source, &path) {
            Ok(()) => {
                return Ok(StagedClipboardImage {
                    paste_text: path.to_string_lossy().into_owned(),
                    path,
                });
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }

    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "failed to allocate unique clipboard image staging path",
    ))
}

fn image_extension(media_type: &str) -> Option<&'static str> {
    match media_type {
        "image/png" => Some("png"),
        "image/jpeg" => Some("jpg"),
        "image/gif" => Some("gif"),
        "image/webp" => Some("webp"),
        "image/bmp" => Some("bmp"),
        _ => None,
    }
}

fn materialize_one(source: &Path, destination: &Path) -> io::Result<()> {
    match fs::hard_link(source, destination) {
        Ok(()) => {
            restrict_materialized_permissions(destination)?;
            return Ok(());
        }
        Err(error) if error.kind() == io::ErrorKind::CrossesDevices => {}
        Err(error) => return Err(error),
    }

    let mut source = fs::File::open(source)?;
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    let mut destination_file = options.open(destination)?;
    if let Err(error) = io::copy(&mut source, &mut destination_file)
        .and_then(|_| destination_file.flush())
    {
        drop(destination_file);
        let _ = fs::remove_file(destination);
        return Err(error);
    }
    Ok(())
}
#[cfg(unix)]
fn restrict_materialized_permissions(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt as _;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))
}

#[cfg(not(unix))]
fn restrict_materialized_permissions(_path: &Path) -> io::Result<()> {
    Ok(())
}


fn staging_dir() -> PathBuf {
    #[cfg(unix)]
    let user_id = unsafe { libc::geteuid() };
    #[cfg(windows)]
    let user_id = std::process::id();
    std::env::temp_dir().join(format!("axis-clipboard-images-{user_id}"))
}

fn ensure_staging_dir() -> io::Result<PathBuf> {
    let dir = staging_dir();
    fs::create_dir_all(&dir)?;
    let metadata = fs::symlink_metadata(&dir)?;
    if !metadata.is_dir() || metadata.file_type().is_symlink() {
        return Err(io::Error::other(format!(
            "clipboard image staging path is not a directory: {}",
            dir.display()
        )));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))?;
    }
    Ok(dir)
}

fn cleanup_stale(dir: &Path) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        let Ok(modified) = metadata.modified() else {
            continue;
        };
        if SystemTime::now()
            .duration_since(modified)
            .unwrap_or_default()
            > STAGED_CLIPBOARD_IMAGE_MAX_AGE
        {
            let _ = fs::remove_file(path);
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use std::os::unix::fs::PermissionsExt as _;

    #[test]
    fn materialized_png_is_receiver_readable_and_image_typed() {
        let source = std::env::temp_dir().join(format!(
            "axis-link-clipboard-source-{}",
            std::process::id()
        ));
        std::fs::write(&source, b"png-bytes").unwrap();

        let staged = super::materialize(7, &source, "image/png").unwrap();

        assert!(staged.path.is_absolute());
        assert_eq!(
            staged.path.extension().and_then(std::ffi::OsStr::to_str),
            Some("png")
        );
        assert_eq!(staged.paste_text, staged.path.to_string_lossy());
        assert_eq!(std::fs::read(&staged.path).unwrap(), b"png-bytes");
        assert_eq!(
            std::fs::metadata(&staged.path)
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );

        let _ = std::fs::remove_file(source);
        let _ = std::fs::remove_file(staged.path);
    }
}
