use std::path::{Path, PathBuf};

use crate::protocol::axis_link_v1::generated::{
    api_operation_arguments, ApiRequestBrowserOpenParams, OperationCode,
};

const USAGE: &str = "usage: axis browser open <url>";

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
    for value in args {
        if value.starts_with('-') || url.is_some() {
            eprintln!("{USAGE}");
            return Ok((2, None));
        }
        url = Some(value.to_owned());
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
    let authority = super::pane_authority(&pane_id)?;
    let result = super::send_operation(
        OperationCode::OperationBrowserOpen,
        super::api_operation_arguments_with_authority(
            api_operation_arguments::Value::BrowserOpen(ApiRequestBrowserOpenParams {
                pane_id: Some(pane_id),
                url: Some(url),
            }),
            Some(authority),
        ),
    );
    let (code, error_code) = match result {
        Ok(result) => {
            if print_response {
                println!(
                    "{}",
                    serde_json::to_string(&result).map_err(std::io::Error::other)?
                );
            }
            (0, None)
        }
        Err(error) => {
            let code = match &error {
                crate::api::client::ApiClientError::Remote(error) => {
                    Some(format!("{:?}", error.code).to_ascii_lowercase())
                }
                _ => None,
            };
            if print_response {
                eprintln!(
                    "{}",
                    serde_json::json!({"error": {"message": error.to_string()}})
                );
            }
            (1, code)
        }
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
    browser_open_inner(&args, mode == "axis-browser").map(|(code, _)| Some(code))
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
    fn callback_port_option_is_not_a_cli_surface() {
        let args = vec![
            "https://example.com".to_owned(),
            "--callback-port".to_owned(),
            "9".to_owned(),
        ];
        assert_eq!(super::browser_open(&args).unwrap(), 2);
    }
}
