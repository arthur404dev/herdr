use crate::control_plane_read::ControlPlaneClient;

pub(super) fn run_catalog_command(args: &[String]) -> std::io::Result<i32> {
    if args != ["--json"] {
        eprintln!("usage: axis catalog --json");
        return Ok(2);
    }
    let config = crate::config::load_live_config()
        .map_err(|errors| std::io::Error::other(errors.join("; ")))?
        .config;
    let service = crate::connection::ConnectionService::from_config(&config)
        .map_err(|error| std::io::Error::other(error.message))?;
    let mut client = ControlPlaneClient::new(service);
    client.refresh_sessions_only();
    println!("{}", public_catalog_json(client.catalog())?);
    Ok(0)
}

fn public_catalog_json(
    catalog: &crate::control_plane_read::ControlPlaneCatalog,
) -> std::io::Result<String> {
    let mut public = catalog.clone();
    public.runtime_snapshots.clear();
    serde_json::to_string(&public).map_err(std::io::Error::other)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn public_catalog_json_omits_internal_runtime_snapshot_markers() {
        let mut catalog = crate::control_plane_read::ControlPlaneCatalog::default();
        catalog
            .runtime_snapshots
            .push(crate::control_plane::SessionRef {
                connection: "local".into(),
                session: "main".into(),
            });

        let value: serde_json::Value =
            serde_json::from_str(&public_catalog_json(&catalog).unwrap()).unwrap();
        assert!(value.get("runtime_snapshots").is_none());
        assert_eq!(catalog.runtime_snapshots.len(), 1);
    }
}
