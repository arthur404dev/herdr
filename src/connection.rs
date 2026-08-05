use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::time::Duration;

use serde::Serialize;

use crate::control_plane::{
    ConnectionConfig, ConnectionConfigs, RemoteTransport as ConfigTransport, SessionRef,
};

const DEFAULT_CHECK_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ConnectionRecord {
    pub name: String,
    pub kind: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub transport: Option<ConfigTransport>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_session: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub propagate_keybindings: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ConnectionReadiness {
    pub connection: ConnectionRecord,
    pub ready: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub axis_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<ConnectionError>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ConnectionError {
    pub code: &'static str,
    pub message: String,
}

#[derive(Clone)]
pub struct ConnectionService {
    configs: ConnectionConfigs,
    #[cfg(unix)]
    manage_ssh_config: bool,
}

// The UI-independent switch API is consumed by the next control-plane client task;
// the CLI currently exercises only begin_attachment + run.
#[allow(dead_code)]
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum AttachmentState {
    Connected {
        connection: String,
        session: String,
    },
    Disconnected {
        connection: String,
        session: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        error: Option<ConnectionError>,
    },
}

#[allow(dead_code)] // See AttachmentState: switch/retry is the downstream client seam.
pub struct ClientAttachment {
    state: AttachmentState,
    resource: Option<AttachmentResource>,
    propagate_keybindings: bool,
}

enum AttachmentResource {
    Local {
        socket: std::path::PathBuf,
    },
    #[cfg(unix)]
    Remote(crate::remote::PreparedNamedConnection),
    #[cfg(test)]
    Fake {
        socket: std::path::PathBuf,
        dropped: Arc<AtomicBool>,
    },
}

#[cfg(test)]
impl Drop for AttachmentResource {
    fn drop(&mut self) {
        if let AttachmentResource::Fake { dropped, .. } = self {
            dropped.store(true, Ordering::Release);
        }
    }
}

#[allow(dead_code)] // See AttachmentState: the CLI currently consumes only run().
impl ClientAttachment {
    #[cfg(test)]
    pub(crate) fn test_fake(socket: std::path::PathBuf, dropped: Arc<AtomicBool>) -> Self {
        Self {
            state: AttachmentState::Connected {
                connection: "local".into(),
                session: "test".into(),
            },
            resource: Some(AttachmentResource::Fake { socket, dropped }),
            propagate_keybindings: true,
        }
    }

    pub fn state(&self) -> &AttachmentState {
        &self.state
    }

    pub fn socket(&self) -> Option<&std::path::Path> {
        match self.resource.as_ref()? {
            AttachmentResource::Local { socket } => Some(socket),
            #[cfg(unix)]
            AttachmentResource::Remote(remote) => Some(&remote.socket),
            #[cfg(test)]
            AttachmentResource::Fake { socket, .. } => Some(socket),
        }
    }

    #[cfg(unix)]
    pub fn is_remote(&self) -> bool {
        matches!(self.resource.as_ref(), Some(AttachmentResource::Remote(_)))
    }

    pub fn switch(
        &mut self,
        service: &ConnectionService,
        connection: &str,
        session: Option<&str>,
    ) -> Result<(), ConnectionError> {
        let session = service.session(connection, session)?;
        // Drop the old bridge first: a client owns at most one target, while the
        // server-owned session and panes continue independently.
        self.resource = None;
        self.state = AttachmentState::Disconnected {
            connection: connection.into(),
            session: session.clone(),
            error: None,
        };
        let propagate_keybindings = match service.propagate_keybindings(connection) {
            Ok(value) => value,
            Err(error) => {
                return self.finish_switch(
                    connection,
                    session,
                    self.propagate_keybindings,
                    Err(error),
                )
            }
        };
        let prepared = service.prepare_attachment(connection, &session);
        self.finish_switch(connection, session, propagate_keybindings, prepared)
    }

    fn finish_switch(
        &mut self,
        connection: &str,
        session: String,
        propagate_keybindings: bool,
        prepared: Result<AttachmentResource, ConnectionError>,
    ) -> Result<(), ConnectionError> {
        match prepared {
            Ok(resource) => {
                self.resource = Some(resource);
                self.propagate_keybindings = propagate_keybindings;
                self.state = AttachmentState::Connected {
                    connection: connection.into(),
                    session,
                };
                Ok(())
            }
            Err(error) => {
                self.state = AttachmentState::Disconnected {
                    connection: connection.into(),
                    session,
                    error: Some(error.clone()),
                };
                Err(error)
            }
        }
    }

    pub fn retry(&mut self, service: &ConnectionService) -> Result<(), ConnectionError> {
        let AttachmentState::Disconnected {
            connection,
            session,
            ..
        } = self.state.clone()
        else {
            return Ok(());
        };
        self.switch(service, &connection, Some(&session))
    }

    pub fn run(self) -> Result<(), ConnectionError> {
        let socket = self
            .socket()
            .map(std::path::Path::to_path_buf)
            .ok_or_else(|| ConnectionError {
                code: "disconnected",
                message: "client attachment is disconnected; retry before running it".into(),
            })?;
        #[cfg(unix)]
        let (connection, session) = match &self.state {
            AttachmentState::Connected {
                connection,
                session,
            } => (connection.clone(), session.clone()),
            AttachmentState::Disconnected { .. } => {
                return Err(ConnectionError {
                    code: "disconnected",
                    message: "client attachment is disconnected; retry before running it".into(),
                })
            }
        };
        #[cfg(unix)]
        {
            let keybindings = if self.propagate_keybindings {
                crate::remote::RemoteKeybindings::Local
            } else {
                crate::remote::RemoteKeybindings::Server
            };
            crate::remote::run_client_at(&socket, keybindings, &connection, &session, move || {
                drop(self)
            })
            .map_err(|error| ConnectionError {
                code: "attach_failed",
                message: error.to_string(),
            })
        }
        #[cfg(windows)]
        {
            let _ = socket;
            let launch =
                crate::client::ClientLaunchContext::capture().map_err(|error| ConnectionError {
                    code: "attach_failed",
                    message: error.to_string(),
                })?;
            crate::client::run_client(launch).map_err(|error| ConnectionError {
                code: "attach_failed",
                message: error.to_string(),
            })
        }
    }

    pub fn disconnect(&mut self) {
        self.resource = None;
        let (connection, session) = match &self.state {
            AttachmentState::Connected {
                connection,
                session,
            }
            | AttachmentState::Disconnected {
                connection,
                session,
                ..
            } => (connection.clone(), session.clone()),
        };
        self.state = AttachmentState::Disconnected {
            connection,
            session,
            error: None,
        };
    }
}

/// Typed Automation Link client. A remote bridge is retained for the connection lifetime.
pub struct RuntimeApiClient {
    client: crate::protocol::axis_link_v1::automation_client::AutomationClient,
    #[cfg(unix)]
    _remote: Option<crate::remote::PreparedNamedConnection>,
}

impl RuntimeApiClient {
    pub fn server_hello(&self) -> &crate::protocol::axis_link_v1::generated::ServerHello {
        self.client.server_hello()
    }

    pub fn request(
        &mut self,
        operation: crate::protocol::axis_link_v1::generated::OperationCode,
        arguments: crate::protocol::axis_link_v1::generated::OperationArguments,
        timeout: Duration,
    ) -> Result<
        crate::protocol::axis_link_v1::generated::OperationResult,
        crate::protocol::axis_link_v1::automation_client::AutomationClientError,
    > {
        self.client.request(operation, arguments, timeout)
    }

    pub fn subscribe(
        &mut self,
        domain: crate::protocol::axis_link_v1::generated::Domain,
        after_revision: u64,
        timeout: Duration,
    ) -> Result<
        crate::protocol::axis_link_v1::generated::Snapshot,
        crate::protocol::axis_link_v1::automation_client::AutomationClientError,
    > {
        self.client.subscribe(domain, after_revision, timeout)
    }

    pub fn resync(
        &mut self,
        domain: crate::protocol::axis_link_v1::generated::Domain,
        timeout: Duration,
    ) -> Result<
        crate::protocol::axis_link_v1::generated::Snapshot,
        crate::protocol::axis_link_v1::automation_client::AutomationClientError,
    > {
        self.client.resync(domain, timeout)
    }

    pub fn next_update(
        &mut self,
        timeout: Duration,
    ) -> Result<
        crate::protocol::axis_link_v1::automation_client::SubscriptionUpdate,
        crate::protocol::axis_link_v1::automation_client::AutomationClientError,
    > {
        self.client.next_update(timeout)
    }
}

impl ConnectionService {
    pub fn from_config(config: &crate::config::Config) -> Result<Self, ConnectionError> {
        crate::control_plane::validate_connections_detailed(&config.connections).map_err(
            |message| ConnectionError {
                code: "invalid_config",
                message,
            },
        )?;
        let mut configs = config.connections.clone();
        configs
            .entry("local".into())
            .or_insert_with(|| ConnectionConfig::Local {
                default_session: None,
                keybindings: Default::default(),
            });
        Ok(Self {
            configs,
            #[cfg(unix)]
            manage_ssh_config: config.remote.manage_ssh_config,
        })
    }

    pub fn supports_attachment(&self, connection: &str) -> bool {
        let Ok(config) = self.config(connection) else {
            return false;
        };
        match config {
            ConnectionConfig::Local { .. } => true,
            ConnectionConfig::Remote { .. } => {
                #[cfg(unix)]
                {
                    use crate::remote::RemoteTransport;
                    crate::remote::select_transport(config, self.manage_ssh_config)
                        .is_ok_and(|transport| transport.capabilities().long_lived_bridge)
                }
                #[cfg(windows)]
                {
                    false
                }
            }
        }
    }

    pub fn runtime_api(
        &self,
        connection: &str,
        session: &str,
    ) -> Result<RuntimeApiClient, ConnectionError> {
        let config = self.config(connection)?;
        match config {
            ConnectionConfig::Local { .. } => {
                let client = crate::protocol::axis_link_v1::automation_client::AutomationClient::connect_endpoint(
                    local_automation_endpoint(session),
                )
                .map_err(link_error)?;
                Ok(RuntimeApiClient {
                    client,
                    #[cfg(unix)]
                    _remote: None,
                })
            }
            ConnectionConfig::Remote { .. } => {
                #[cfg(unix)]
                {
                    let remote = crate::remote::prepare_named_connection(
                        config,
                        session,
                        self.manage_ssh_config,
                    )
                    .map_err(|error| ConnectionError {
                        code: "connection",
                        message: error.to_string(),
                    })?;
                    let client = crate::protocol::axis_link_v1::automation_client::AutomationClient::connect_at(&remote.socket)
                        .map_err(link_error)?;
                    Ok(RuntimeApiClient {
                        client,
                        _remote: Some(remote),
                    })
                }
                #[cfg(windows)]
                {
                    Err(ConnectionError {
                        code: "unsupported",
                        message: "remote connections are not supported on Windows".into(),
                    })
                }
            }
        }
    }

    pub fn list(&self) -> Vec<ConnectionRecord> {
        let local = self
            .configs
            .get("local")
            .map(|config| record("local", config));
        local
            .into_iter()
            .chain(
                self.configs
                    .iter()
                    .filter(|(name, _)| name.as_str() != "local")
                    .map(|(name, config)| record(name, config)),
            )
            .collect()
    }

    pub fn show(&self, name: &str) -> Result<ConnectionRecord, ConnectionError> {
        self.configs
            .get(name)
            .map(|config| record(name, config))
            .ok_or_else(|| ConnectionError {
                code: "unknown_connection",
                message: format!("connection {name} was not found"),
            })
    }

    pub fn propagate_keybindings(&self, name: &str) -> Result<bool, ConnectionError> {
        Ok(match self.config(name)? {
            ConnectionConfig::Local { .. } => true,
            ConnectionConfig::Remote {
                propagate_keybindings,
                ..
            } => *propagate_keybindings,
        })
    }

    pub fn default_session(&self, name: &str) -> Result<String, ConnectionError> {
        let config = self.config(name)?;
        Ok(match config {
            ConnectionConfig::Local {
                default_session, ..
            }
            | ConnectionConfig::Remote {
                default_session, ..
            } => default_session.clone(),
        }
        .unwrap_or_else(|| crate::session::DEFAULT_SESSION_NAME.into()))
    }

    pub fn begin_attachment(
        &self,
        name: &str,
        session: Option<&str>,
    ) -> Result<ClientAttachment, ConnectionError> {
        let session = self.session(name, session)?;
        let resource = self.prepare_attachment(name, &session)?;
        Ok(ClientAttachment {
            state: AttachmentState::Connected {
                connection: name.into(),
                session,
            },
            resource: Some(resource),
            propagate_keybindings: self.propagate_keybindings(name)?,
        })
    }

    pub fn begin_existing_reconnect_attachment(
        &self,
        target: &SessionRef,
    ) -> Result<ClientAttachment, ConnectionError> {
        target.validate().map_err(|_| ConnectionError {
            code: "invalid_session",
            message: "invalid reconnect session target".into(),
        })?;
        let resource = self.prepare_existing_attachment(&target.connection, &target.session)?;
        Ok(ClientAttachment {
            state: AttachmentState::Connected {
                connection: target.connection.clone(),
                session: target.session.clone(),
            },
            resource: Some(resource),
            propagate_keybindings: self.propagate_keybindings(&target.connection)?,
        })
    }

    fn prepare_existing_attachment(
        &self,
        name: &str,
        session: &str,
    ) -> Result<AttachmentResource, ConnectionError> {
        let config = self.config(name)?;
        match config {
            ConnectionConfig::Local { .. } => {
                let session_name =
                    (session != crate::session::DEFAULT_SESSION_NAME).then_some(session);
                let api_socket = crate::session::api_socket_path_for(session_name);
                let status =
                    crate::api::read_runtime_status_at(&api_socket, Duration::from_millis(500))
                        .map_err(|error| ConnectionError {
                            code: "attach_failed",
                            message: format!("target session status is unavailable: {error}"),
                        })?
                        .ok_or_else(|| ConnectionError {
                            code: "attach_failed",
                            message: format!("target session {session} is not running"),
                        })?;
                if status.product.protocol_major_min > 1 || status.product.protocol_major_max < 1 {
                    return Err(ConnectionError {
                        code: "attach_failed",
                        message: format!(
                            "target session {session} uses an incompatible Axis Link protocol"
                        ),
                    });
                }
                Ok(AttachmentResource::Local { socket: api_socket })
            }
            ConnectionConfig::Remote { .. } => {
                #[cfg(unix)]
                {
                    crate::remote::prepare_existing_named_connection(
                        config,
                        session,
                        self.manage_ssh_config,
                    )
                    .map(AttachmentResource::Remote)
                    .map_err(|error| ConnectionError {
                        code: "attach_failed",
                        message: error.to_string(),
                    })
                }
                #[cfg(windows)]
                {
                    Err(ConnectionError {
                        code: "unsupported",
                        message: "remote connections are not supported on Windows".into(),
                    })
                }
            }
        }
    }

    fn prepare_attachment(
        &self,
        name: &str,
        session: &str,
    ) -> Result<AttachmentResource, ConnectionError> {
        let config = self.config(name)?;
        match config {
            ConnectionConfig::Local { .. } => {
                crate::session::configure_from_args(&[
                    "axis".into(),
                    "--session".into(),
                    session.into(),
                ])
                .map_err(|message| ConnectionError {
                    code: "invalid_session",
                    message,
                })?;
                crate::server::autodetect::ensure_server_ready().map_err(|error| {
                    ConnectionError {
                        code: "attach_failed",
                        message: error.to_string(),
                    }
                })?;
                Ok(AttachmentResource::Local {
                    socket: crate::api::link_socket_path(),
                })
            }
            ConnectionConfig::Remote { .. } => {
                #[cfg(unix)]
                {
                    crate::remote::prepare_named_connection(config, session, self.manage_ssh_config)
                        .map(AttachmentResource::Remote)
                        .map_err(|error| ConnectionError {
                            code: "attach_failed",
                            message: error.to_string(),
                        })
                }
                #[cfg(windows)]
                {
                    Err(ConnectionError {
                        code: "unsupported",
                        message: "remote connections are not supported on Windows".into(),
                    })
                }
            }
        }
    }

    pub fn attach(&self, name: &str, session: Option<&str>) -> Result<(), ConnectionError> {
        self.begin_attachment(name, session)?.run()
    }

    pub fn check(
        &self,
        name: &str,
        timeout: Option<Duration>,
        cancelled: Arc<AtomicBool>,
    ) -> ConnectionReadiness {
        let connection = match self.show(name) {
            Ok(connection) => connection,
            Err(error) => {
                return ConnectionReadiness {
                    connection: missing_record(name),
                    ready: false,
                    axis_version: None,
                    error: Some(error),
                }
            }
        };
        if cancelled.load(Ordering::Relaxed) {
            return failed(connection, "cancelled", "connection check was cancelled");
        }
        let Some(config) = self.configs.get(name) else {
            return failed(connection, "unknown_connection", "connection was removed");
        };
        if matches!(config, ConnectionConfig::Local { .. }) {
            return ConnectionReadiness {
                connection,
                ready: true,
                axis_version: Some(env!("CARGO_PKG_VERSION").into()),
                error: None,
            };
        }
        self.check_remote(
            connection,
            config.clone(),
            timeout.unwrap_or(DEFAULT_CHECK_TIMEOUT),
            cancelled,
        )
    }

    fn session(&self, name: &str, session: Option<&str>) -> Result<String, ConnectionError> {
        match session {
            Some(session) => Ok(session.to_owned()),
            None => self.default_session(name),
        }
    }

    fn config(&self, name: &str) -> Result<&ConnectionConfig, ConnectionError> {
        self.configs.get(name).ok_or_else(|| ConnectionError {
            code: "unknown_connection",
            message: format!("connection {name} was not found"),
        })
    }

    #[cfg(unix)]
    fn check_remote(
        &self,
        connection: ConnectionRecord,
        config: ConnectionConfig,
        timeout: Duration,
        cancelled: Arc<AtomicBool>,
    ) -> ConnectionReadiness {
        if cancelled.load(Ordering::Relaxed) {
            return failed(connection, "cancelled", "connection check was cancelled");
        }
        let session = match &config {
            ConnectionConfig::Remote {
                default_session, ..
            } => default_session
                .as_deref()
                .unwrap_or(crate::session::DEFAULT_SESSION_NAME),
            ConnectionConfig::Local { .. } => unreachable!(),
        };
        let remote = match crate::remote::prepare_existing_named_connection(
            &config,
            session,
            self.manage_ssh_config,
        ) {
            Ok(remote) => remote,
            Err(error) => return failed(connection, "unavailable", error.to_string()),
        };
        match crate::protocol::axis_link_v1::automation_client::AutomationClient::connect_at_with_timeout(
            &remote.socket,
            timeout,
        ) {
            Ok(client) => ConnectionReadiness {
                connection,
                ready: true,
                axis_version: client
                    .server_hello()
                    .product
                    .as_ref()
                    .map(|p| p.version.clone()),
                error: None,
            },
            Err(error) => failed(connection, "protocol", error.to_string()),
        }
    }

    #[cfg(windows)]
    fn check_remote(
        &self,
        connection: ConnectionRecord,
        _config: ConnectionConfig,
        _timeout: Duration,
        _cancelled: Arc<AtomicBool>,
    ) -> ConnectionReadiness {
        failed(
            connection,
            "unsupported",
            "remote connections are not supported on Windows",
        )
    }
}

fn link_error(
    error: crate::protocol::axis_link_v1::automation_client::AutomationClientError,
) -> ConnectionError {
    ConnectionError {
        code: "connection",
        message: error.to_string(),
    }
}

fn local_automation_endpoint(
    session: &str,
) -> crate::protocol::axis_link_v1::automation_client::AutomationEndpoint {
    use crate::protocol::axis_link_v1::automation_client::AutomationEndpoint;

    if session == crate::session::DEFAULT_SESSION_NAME {
        AutomationEndpoint::Canonical
    } else {
        AutomationEndpoint::NamedSession(session.to_owned())
    }
}

fn record(name: &str, config: &ConnectionConfig) -> ConnectionRecord {
    match config {
        ConnectionConfig::Local {
            default_session, ..
        } => ConnectionRecord {
            name: name.into(),
            kind: "local",
            transport: None,
            target: None,
            default_session: default_session.clone(),
            propagate_keybindings: None,
        },
        ConnectionConfig::Remote {
            transport,
            target,
            propagate_keybindings,
            default_session,
            ..
        } => ConnectionRecord {
            name: name.into(),
            kind: "remote",
            transport: Some(*transport),
            target: Some(target.clone()),
            default_session: default_session.clone(),
            propagate_keybindings: Some(*propagate_keybindings),
        },
    }
}

fn missing_record(name: &str) -> ConnectionRecord {
    ConnectionRecord {
        name: name.into(),
        kind: "unknown",
        transport: None,
        target: None,
        default_session: None,
        propagate_keybindings: None,
    }
}

fn failed(
    connection: ConnectionRecord,
    code: &'static str,
    message: impl Into<String>,
) -> ConnectionReadiness {
    ConnectionReadiness {
        connection,
        ready: false,
        axis_version: None,
        error: Some(ConnectionError {
            code,
            message: message.into(),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn service() -> ConnectionService {
        ConnectionService {
            configs: BTreeMap::from([
                (
                    "here".into(),
                    ConnectionConfig::Local {
                        default_session: Some("main".into()),
                        keybindings: BTreeMap::new(),
                    },
                ),
                (
                    "mesh".into(),
                    ConnectionConfig::Remote {
                        transport: ConfigTransport::Netbird,
                        target: "dev.mesh".into(),
                        propagate_keybindings: true,
                        default_session: None,
                        keybindings: BTreeMap::new(),
                    },
                ),
            ]),
            #[cfg(unix)]
            manage_ssh_config: false,
        }
    }

    #[test]
    fn remote_keybinding_propagation_is_per_connection() {
        let service = service();
        assert!(service.propagate_keybindings("here").unwrap());
        assert!(service.propagate_keybindings("mesh").unwrap());

        let mut config = crate::config::Config::default();
        config.connections.insert(
            "server-keys".into(),
            ConnectionConfig::Remote {
                transport: ConfigTransport::Openssh,
                target: "server.example".into(),
                propagate_keybindings: false,
                default_session: None,
                keybindings: BTreeMap::new(),
            },
        );
        let service = ConnectionService::from_config(&config).unwrap();
        assert!(!service.propagate_keybindings("server-keys").unwrap());
    }

    #[test]
    fn empty_config_always_exposes_local_first() {
        let service = ConnectionService::from_config(&crate::config::Config::default()).unwrap();
        assert_eq!(
            service.list(),
            vec![ConnectionRecord {
                name: "local".into(),
                kind: "local",
                transport: None,
                target: None,
                default_session: None,
                propagate_keybindings: None,
            }]
        );
        assert_eq!(
            service.default_session("local").unwrap(),
            crate::session::DEFAULT_SESSION_NAME
        );
    }

    #[test]
    fn local_default_runtime_uses_the_root_session_socket() {
        assert_eq!(
            local_automation_endpoint(crate::session::DEFAULT_SESSION_NAME).path(),
            crate::api::link_socket_path()
        );
        assert_eq!(
            local_automation_endpoint("work").path(),
            crate::session::api_socket_path_for(Some("work"))
        );
    }

    #[test]
    fn catalog_is_sorted_normalized_and_secret_free() {
        let records = service().list();
        assert_eq!(
            records
                .iter()
                .map(|record| record.name.as_str())
                .collect::<Vec<_>>(),
            ["here", "mesh"]
        );
        assert_eq!(
            serde_json::to_string(&records).unwrap(),
            r#"[{"name":"here","kind":"local","default_session":"main"},{"name":"mesh","kind":"remote","transport":"netbird","target":"dev.mesh","propagate_keybindings":true}]"#
        );
    }

    #[test]
    fn session_defaults_apply_and_explicit_override_wins() {
        let service = service();
        assert_eq!(service.default_session("here").unwrap(), "main");
        assert_eq!(
            service.default_session("mesh").unwrap(),
            crate::session::DEFAULT_SESSION_NAME
        );
        assert_eq!(
            service.session("here", Some("override")).unwrap(),
            "override"
        );
    }

    #[test]
    fn local_check_needs_no_transport_and_cancel_wins() {
        let service = service();
        assert!(
            service
                .check("here", None, Arc::new(AtomicBool::new(false)))
                .ready
        );
        let cancelled = Arc::new(AtomicBool::new(true));
        assert_eq!(
            service.check("here", None, cancelled).error.unwrap().code,
            "cancelled"
        );
    }

    #[test]
    fn unknown_connection_is_typed() {
        assert_eq!(
            service().show("missing").unwrap_err().code,
            "unknown_connection"
        );
    }

    #[test]
    fn attachment_failure_is_disconnected_and_retryable() {
        let mut attachment = ClientAttachment {
            state: AttachmentState::Connected {
                connection: "here".into(),
                session: "main".into(),
            },
            resource: Some(AttachmentResource::Local {
                socket: "/tmp/old.sock".into(),
            }),
            propagate_keybindings: true,
        };

        let error = attachment
            .switch(&service(), "missing", Some("work"))
            .unwrap_err();
        assert_eq!(error.code, "unknown_connection");
        assert!(attachment.socket().is_none());
        assert!(matches!(
            attachment.state(),
            AttachmentState::Disconnected {
                connection,
                session,
                error: Some(error),
            } if connection == "missing" && session == "work" && error.code == "unknown_connection"
        ));
        assert_eq!(
            attachment.retry(&service()).unwrap_err().code,
            "unknown_connection"
        );
    }

    #[test]
    fn disconnect_preserves_target_without_owning_resources() {
        let mut attachment = ClientAttachment {
            state: AttachmentState::Connected {
                connection: "here".into(),
                session: "main".into(),
            },
            resource: Some(AttachmentResource::Local {
                socket: "/tmp/local.sock".into(),
            }),
            propagate_keybindings: true,
        };
        attachment.disconnect();
        assert!(attachment.socket().is_none());
        assert_eq!(
            attachment.state(),
            &AttachmentState::Disconnected {
                connection: "here".into(),
                session: "main".into(),
                error: None,
            }
        );
    }

    #[test]
    fn live_attachment_state_matrix_covers_switch_retry_and_session_survival() {
        // connected(local) -> disconnected(remote failure) -> connected(remote retry)
        // -> connected(other remote); attachment resources change, session-owned files do not.
        let old_dropped = Arc::new(AtomicBool::new(false));
        let session_evidence =
            std::env::temp_dir().join(format!("axis-old-session-evidence-{}", std::process::id()));
        std::fs::write(&session_evidence, "server-owned").unwrap();
        let mut attachment = ClientAttachment {
            state: AttachmentState::Connected {
                connection: "local".into(),
                session: "main".into(),
            },
            resource: Some(AttachmentResource::Fake {
                socket: "/tmp/local-active.sock".into(),
                dropped: old_dropped.clone(),
            }),
            propagate_keybindings: true,
        };

        attachment.resource = None;
        attachment.state = AttachmentState::Disconnected {
            connection: "remote-a".into(),
            session: "work".into(),
            error: None,
        };
        let failure = ConnectionError {
            code: "connection",
            message: "retryable".into(),
        };
        assert_eq!(
            attachment
                .finish_switch("remote-a", "work".into(), true, Err(failure))
                .unwrap_err()
                .code,
            "connection"
        );
        assert!(old_dropped.load(Ordering::Acquire));

        let remote_a_dropped = Arc::new(AtomicBool::new(false));
        attachment
            .finish_switch(
                "remote-a",
                "work".into(),
                true,
                Ok(AttachmentResource::Fake {
                    socket: "/tmp/remote-a.sock".into(),
                    dropped: remote_a_dropped.clone(),
                }),
            )
            .unwrap();
        attachment.resource = None;
        attachment
            .finish_switch(
                "remote-b",
                "work".into(),
                false,
                Ok(AttachmentResource::Fake {
                    socket: "/tmp/remote-b.sock".into(),
                    dropped: Arc::new(AtomicBool::new(false)),
                }),
            )
            .unwrap();

        assert!(remote_a_dropped.load(Ordering::Acquire));
        assert!(
            session_evidence.exists(),
            "switch must not delete old sessions"
        );
        assert!(matches!(
            attachment.state(),
            AttachmentState::Connected { connection, session }
                if connection == "remote-b" && session == "work"
        ));
        let _ = std::fs::remove_file(session_evidence);
    }

    #[test]
    fn fresh_service_uses_latest_live_config() {
        let _guard = crate::config::test_config_env_lock().lock().unwrap();
        let path = std::env::temp_dir().join(format!(
            "axis-connection-refresh-{}.toml",
            std::process::id()
        ));
        std::fs::write(&path, "[connections.first]\ntype = \"local\"\n").unwrap();
        std::env::set_var(crate::config::CONFIG_PATH_ENV_VAR, &path);
        let loaded = crate::config::load_live_config().unwrap();
        let service = ConnectionService::from_config(&loaded.config).unwrap();
        assert!(service.show("first").is_ok());

        std::fs::write(&path, "[connections.second]\ntype = \"local\"\n").unwrap();
        let loaded = crate::config::load_live_config().unwrap();
        let service = ConnectionService::from_config(&loaded.config).unwrap();
        assert!(service.show("first").is_err());
        assert!(service.show("second").is_ok());

        std::env::remove_var(crate::config::CONFIG_PATH_ENV_VAR);
        let _ = std::fs::remove_file(path);
    }
}
