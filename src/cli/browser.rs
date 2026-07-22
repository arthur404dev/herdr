use std::path::{Path, PathBuf};

use crate::api::schema::{BrowserOpenParams, Method, Request};

const USAGE: &str = "usage: axis browser open <url> [--callback-port PORT]";

pub(super) fn run_browser_command(args: &[String]) -> std::io::Result<i32> {
    match args.first().map(String::as_str) {
        Some("open") => browser_open(&args[1..]),
        Some("help" | "--help" | "-h") => {
            eprintln!("{USAGE}");
            Ok(0)
        }
        _ => {
            eprintln!("{USAGE}");
            Ok(2)
        }
    }
}

fn browser_open(args: &[String]) -> std::io::Result<i32> {
    browser_open_inner(args, true).map(|(code, _)| code)
}

fn browser_open_inner(
    args: &[String],
    print_response: bool,
) -> std::io::Result<(i32, Option<String>)> {
    let mut url = None;
    let mut callback_port = None;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--callback-port" => {
                let Some(value) = args.get(index + 1) else {
                    eprintln!("{USAGE}");
                    return Ok((2, None));
                };
                callback_port = match value.parse::<u16>() {
                    Ok(0) | Err(_) => {
                        eprintln!("callback port must be between 1 and 65535");
                        return Ok((2, None));
                    }
                    Ok(port) => Some(port),
                };
                index += 2;
            }
            value if value.starts_with('-') || url.is_some() => {
                eprintln!("{USAGE}");
                return Ok((2, None));
            }
            value => {
                url = Some(value.to_owned());
                index += 1;
            }
        }
    }
    let Some(url) = url else {
        eprintln!("{USAGE}");
        return Ok((2, None));
    };
    let pane_id = match std::env::var(crate::integration::AXIS_PANE_ID_ENV_VAR) {
        Ok(value) if !value.trim().is_empty() => value,
        _ => {
            eprintln!("axis browser open must run inside an Axis pane");
            return Ok((1, None));
        }
    };
    let response = super::send_request(&Request {
        id: "cli:browser:open".into(),
        method: Method::BrowserOpen(BrowserOpenParams {
            pane_id,
            url,
            callback_port,
        }),
    })?;
    let error_code = response
        .get("error")
        .and_then(|error| error.get("code"))
        .and_then(serde_json::Value::as_str)
        .map(str::to_owned);
    let code = if print_response {
        super::print_response(&response)?
    } else if error_code.is_some() {
        1
    } else {
        0
    };
    Ok((code, error_code))
}

pub(crate) fn maybe_run_opener(raw_args: &[String]) -> std::io::Result<Option<i32>> {
    let Some(mode) = raw_args
        .first()
        .and_then(|arg| Path::new(arg).file_name())
        .and_then(|name| name.to_str())
    else {
        return Ok(None);
    };
    if !matches!(mode, "axis-browser" | "xdg-open") {
        return Ok(None);
    }
    if raw_args.len() != 2 {
        eprintln!("usage: {mode} <url>");
        return Ok(Some(2));
    }
    let args = vec![raw_args[1].clone()];
    match browser_open_inner(&args, mode == "axis-browser") {
        Ok((_code, error))
            if mode == "xdg-open" && error.as_deref() == Some("browser_client_unavailable") =>
        {
            Ok(Some(run_downstream_xdg_open(&raw_args[1])?))
        }
        Ok((code, _)) => Ok(Some(code)),
        Err(_error) if mode == "xdg-open" => Ok(Some(run_downstream_xdg_open(&raw_args[1])?)),
        Err(error) => Err(error),
    }
}

#[cfg(unix)]
fn run_downstream_xdg_open(url: &str) -> std::io::Result<i32> {
    use std::os::unix::process::CommandExt;

    let helper_dir = helper_dir();
    let current_exe = std::env::current_exe()?.canonicalize()?;
    let downstream = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .filter(|dir| dir != &helper_dir)
        .map(|dir| dir.join("xdg-open"))
        .find(|candidate| {
            candidate.is_file()
                && candidate
                    .canonicalize()
                    .is_ok_and(|path| path != current_exe)
        })
        .ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "downstream xdg-open not found",
            )
        })?;
    Err(std::process::Command::new(downstream).arg(url).exec())
}

#[cfg(not(unix))]
fn run_downstream_xdg_open(_url: &str) -> std::io::Result<i32> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "xdg-open fallback is unsupported",
    ))
}

#[cfg(unix)]
pub(crate) fn install_helpers() -> std::io::Result<PathBuf> {
    use std::os::unix::fs::{symlink, DirBuilderExt, MetadataExt, PermissionsExt};
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_LINK: AtomicU64 = AtomicU64::new(0);

    let dir = helper_dir();
    match std::fs::DirBuilder::new().mode(0o700).create(&dir) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            let metadata = std::fs::symlink_metadata(&dir)?;
            if !metadata.is_dir()
                || metadata.file_type().is_symlink()
                || metadata.uid() != unsafe { libc::geteuid() }
                || metadata.permissions().mode() & 0o077 != 0
            {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "Axis browser helper directory is not private",
                ));
            }
        }
        Err(error) => return Err(error),
    }
    let executable = std::env::current_exe()?;
    for name in ["axis-browser", "xdg-open"] {
        let link = dir.join(name);
        let temporary = dir.join(format!(
            ".{name}.{}.{}",
            std::process::id(),
            NEXT_LINK.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_file(&temporary);
        symlink(&executable, &temporary)?;
        std::fs::rename(&temporary, &link)?;
    }
    Ok(dir)
}

#[cfg(not(unix))]
pub(crate) fn install_helpers() -> std::io::Result<PathBuf> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "browser helpers are unsupported",
    ))
}

#[cfg(unix)]
fn helper_dir() -> PathBuf {
    let base = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    let config_dir = crate::config::config_dir();
    let app = config_dir
        .file_name()
        .unwrap_or_else(|| std::ffi::OsStr::new("axis"));
    base.join(format!("{}-browser-{}", app.to_string_lossy(), unsafe {
        libc::geteuid()
    }))
}

#[cfg(test)]
mod tests {
    #[test]
    fn callback_port_rejects_zero() {
        let args = vec![
            "https://example.com".to_owned(),
            "--callback-port".to_owned(),
            "0".to_owned(),
        ];
        assert_eq!(super::browser_open(&args).unwrap(), 2);
    }
}
