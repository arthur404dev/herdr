use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::time::Duration;

use serde::Serialize;

use crate::control_plane::{
    ConnectionConfig, ConnectionConfigs, RemoteTransport as ConfigTransport, SessionRef,
};
use crate::control_plane::{
    HostControlRequest, HostControlResponse, HostRequest, HostResult,
    HOST_CONTROL_PROTOCOL_VERSION, MAX_CATALOG_ENTITIES, MAX_CATALOG_SESSIONS,
};

const DEFAULT_CHECK_TIMEOUT: Duration = Duration::from_secs(10);

fn is_false(value: &bool) -> bool {
    !*value
}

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
    #[serde(skip_serializing_if = "is_false")]
    pub auto_forward_ports: bool,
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
    pub(crate) fn gateway(&self) -> Option<std::net::SocketAddr> {
        match self.resource.as_ref()? {
            AttachmentResource::Remote(remote) => remote.gateway,
            _ => None,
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
            let gateway = self.gateway();
            let keybindings = if self.propagate_keybindings {
                crate::remote::RemoteKeybindings::Local
            } else {
                crate::remote::RemoteKeybindings::Server
            };
            crate::remote::run_client_at(
                &socket,
                keybindings,
                &connection,
                &session,
                gateway,
                move || drop(self),
            )
            .map_err(|error| ConnectionError {
                code: "attach_failed",
                message: error.to_string(),
            })
        }
        #[cfg(windows)]
        {
            let _ = socket;
            Err(ConnectionError {
                code: "unsupported",
                message: "typed client attachment is not supported on Windows".into(),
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

pub struct HostControlClient<'a> {
    service: &'a ConnectionService,
    connection: String,
}

/// A typed session API client. The bridge is retained for the lifetime of remote requests.
pub struct RuntimeApiClient {
    client: crate::api::client::ApiClient,
    #[cfg(unix)]
    _remote: Option<crate::remote::PreparedNamedConnection>,
}

impl RuntimeApiClient {
    pub fn request(
        &self,
        id: impl Into<String>,
        method: crate::api::schema::Method,
    ) -> Result<crate::api::schema::SuccessResponse, crate::api::client::ApiClientError> {
        self.client.request(crate::api::schema::Request {
            id: id.into(),
            method,
        })
    }

    pub fn subscribe(
        &self,
        id: impl Into<String>,
        params: crate::api::schema::EventsSubscribeParams,
        read_timeout: Option<Duration>,
    ) -> Result<crate::api::client::EventStream, crate::api::client::ApiClientError> {
        let (_, stream) = self.client.subscribe(id, params, read_timeout)?;
        Ok(stream)
    }

    pub fn status(&self) -> Result<crate::api::RuntimeStatus, crate::api::client::ApiClientError> {
        self.client.status()
    }
}

impl<'a> HostControlClient<'a> {
    pub fn execute(&self, request: HostRequest) -> Result<HostResult, ConnectionError> {
        let request = HostControlRequest {
            version: HOST_CONTROL_PROTOCOL_VERSION,
            id: "session-cli".into(),
            request,
        };
        let expected_id = request.id.clone();
        let response = if self.connection == "local"
            || matches!(
                self.service.configs.get(&self.connection),
                Some(ConnectionConfig::Local { .. })
            ) {
            crate::host_control::HostControl.execute(request)
        } else {
            self.execute_remote(request)?
        };
        if response_id(&response) != expected_id {
            return Err(ConnectionError {
                code: "protocol",
                message: "host control response correlation ID did not match request".into(),
            });
        }
        match response {
            HostControlResponse::Success { result, .. } => {
                validate_host_local_result(&result)?;
                Ok(rewrite_result_connection(result, &self.connection))
            }
            HostControlResponse::Error { error, .. } => Err(ConnectionError {
                code: control_error_code(error.code),
                message: error.message,
            }),
        }
    }

    #[cfg(unix)]
    fn execute_remote(
        &self,
        request: HostControlRequest,
    ) -> Result<HostControlResponse, ConnectionError> {
        use crate::remote::{HelperCommand, HelperControl, RemoteTransport};
        let config = self.service.config(&self.connection)?;
        let transport = crate::remote::select_transport(config, self.service.manage_ssh_config)
            .map_err(|error| ConnectionError {
                code: transport_error_code(error.kind),
                message: error.to_string(),
            })?;
        let mut input = serde_json::to_vec(&request).map_err(|error| ConnectionError {
            code: "internal_error",
            message: error.to_string(),
        })?;
        input.push(b'\n');
        let output = transport
            .execute_helper(
                HelperCommand::HostControl { axis: "axis" },
                &input,
                HelperControl::default(),
            )
            .map_err(|error| ConnectionError {
                code: transport_error_code(error.kind),
                message: error.to_string(),
            })?;
        serde_json::from_slice(&output.stdout).map_err(|_| ConnectionError {
            code: "protocol",
            message: "remote host returned an invalid control response".into(),
        })
    }

    #[cfg(windows)]
    fn execute_remote(
        &self,
        _request: HostControlRequest,
    ) -> Result<HostControlResponse, ConnectionError> {
        Err(ConnectionError {
            code: "unsupported",
            message: "remote connections are not supported on Windows".into(),
        })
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

    #[cfg(unix)]
    fn fleet_connection_config(&self, connection: &str) -> ConnectionConfig {
        self.configs
            .get(connection)
            .cloned()
            .unwrap_or_else(|| ConnectionConfig::Remote {
                transport: ConfigTransport::Openssh,
                target: connection.to_string(),
                propagate_keybindings: true,
                auto_forward_ports: false,
                default_session: None,
                keybindings: Default::default(),
            })
    }

    #[cfg(unix)]
    pub(crate) fn execute_fleet_helper(
        &self,
        connection: &str,
        input: &[u8],
    ) -> Result<std::process::Output, ConnectionError> {
        use crate::remote::{HelperCommand, HelperControl, RemoteTransport};

        let config = self.fleet_connection_config(connection);
        if matches!(config, ConnectionConfig::Local { .. }) {
            return Err(ConnectionError {
                code: "invalid_target",
                message: "local is not a remote fleet transport".into(),
            });
        }
        let transport =
            crate::remote::select_transport(&config, self.manage_ssh_config).map_err(|error| {
                ConnectionError {
                    code: transport_error_code(error.kind),
                    message: error.to_string(),
                }
            })?;
        transport
            .execute_helper(
                HelperCommand::FleetUpdate,
                input,
                HelperControl {
                    timeout: Duration::from_secs(180),
                    ..HelperControl::default()
                },
            )
            .map_err(|error| ConnectionError {
                code: transport_error_code(error.kind),
                message: error.to_string(),
            })
    }

    pub fn host_control(&self, connection: &str) -> Result<HostControlClient<'_>, ConnectionError> {
        if connection != "local" {
            self.config(connection)?;
        }
        Ok(HostControlClient {
            service: self,
            connection: connection.into(),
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
            ConnectionConfig::Local { .. } => Ok(RuntimeApiClient {
                client: crate::api::client::ApiClient::for_target(
                    crate::api::client::ConnectionTarget::LocalSession(
                        (session != crate::session::DEFAULT_SESSION_NAME)
                            .then(|| session.to_owned()),
                    ),
                ),
                #[cfg(unix)]
                _remote: None,
            }),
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
                    let client = crate::api::client::ApiClient::for_target(
                        crate::api::client::ConnectionTarget::SocketPath(remote.socket.clone()),
                    );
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

    pub fn auto_forward_ports(&self, name: &str) -> Result<bool, ConnectionError> {
        Ok(match self.config(name)? {
            ConnectionConfig::Remote {
                auto_forward_ports, ..
            } => *auto_forward_ports,
            ConnectionConfig::Local { .. } => false,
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
                let client_socket = crate::session::client_socket_path_for(session_name);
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
                if status.protocol != Some(crate::protocol::PROTOCOL_VERSION) {
                    return Err(ConnectionError {
                        code: "attach_failed",
                        message: format!(
                            "target session {session} uses an incompatible server protocol"
                        ),
                    });
                }
                Ok(AttachmentResource::Local {
                    socket: client_socket,
                })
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
                    socket: crate::server::socket_paths::client_socket_path(),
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
        use crate::remote::{HelperCommand, HelperControl, RemoteTransport};
        let transport = match crate::remote::select_transport(&config, self.manage_ssh_config) {
            Ok(transport) => transport,
            Err(error) => {
                return failed(
                    connection,
                    transport_error_code(error.kind),
                    error.to_string(),
                )
            }
        };
        let request = HostControlRequest {
            version: HOST_CONTROL_PROTOCOL_VERSION,
            id: "connection-check".into(),
            request: HostRequest::HostStatus {},
        };
        let mut input = match serde_json::to_vec(&request) {
            Ok(input) => input,
            Err(error) => return failed(connection, "internal_error", error.to_string()),
        };
        input.push(b'\n');
        match transport.execute_helper(
            HelperCommand::HostControl { axis: "axis" },
            &input,
            HelperControl { timeout, cancelled },
        ) {
            Ok(output) => decode_check(connection, &output.stdout, &request.id),
            Err(error) => failed(
                connection,
                transport_error_code(error.kind),
                error.to_string(),
            ),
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
            auto_forward_ports: false,
        },
        ConnectionConfig::Remote {
            transport,
            target,
            propagate_keybindings,
            auto_forward_ports,
            default_session,
            ..
        } => ConnectionRecord {
            name: name.into(),
            kind: "remote",
            transport: Some(*transport),
            target: Some(target.clone()),
            default_session: default_session.clone(),
            propagate_keybindings: Some(*propagate_keybindings),
            auto_forward_ports: *auto_forward_ports,
        },
    }
}

fn validate_host_local_result(result: &HostResult) -> Result<(), ConnectionError> {
    if let HostResult::SessionStarted { session } = result {
        if session.reference.connection != "local"
            || crate::session::validate_name(&session.reference.session).is_err()
            || !session.running
        {
            return Err(protocol_error("host returned an invalid started session"));
        }
        return Ok(());
    }
    let HostResult::SessionCatalog { sessions } = result else {
        return Ok(());
    };
    if sessions.len() > MAX_CATALOG_SESSIONS {
        return Err(protocol_error("host returned an oversized runtime catalog"));
    }
    let mut seen = std::collections::HashSet::new();
    let mut entities = 0usize;
    for projection in sessions {
        if projection.session.connection != "local"
            || crate::session::validate_name(&projection.session.session).is_err()
            || !seen.insert(projection.session.session.as_str())
        {
            return Err(protocol_error("host returned an invalid runtime catalog"));
        }
        entities = entities
            .checked_add(
                projection
                    .validate()
                    .map_err(|_| protocol_error("host returned an invalid runtime catalog"))?,
            )
            .filter(|count| *count <= MAX_CATALOG_ENTITIES)
            .ok_or_else(|| protocol_error("host returned an oversized runtime catalog"))?;
    }
    Ok(())
}

fn protocol_error(message: impl Into<String>) -> ConnectionError {
    ConnectionError {
        code: "protocol",
        message: message.into(),
    }
}

fn rewrite_result_connection(mut result: HostResult, connection: &str) -> HostResult {
    match &mut result {
        HostResult::SessionList { sessions, .. } => {
            for session in sessions {
                session.reference.connection = connection.into();
            }
        }
        HostResult::SessionCatalog { sessions } => {
            for session in sessions {
                session.session.connection = connection.into();
            }
        }
        HostResult::SessionCreated { session }
        | HostResult::SessionStarted { session }
        | HostResult::SessionInspected { session } => {
            session.reference.connection = connection.into();
        }
        HostResult::SessionStopped { session, .. }
        | HostResult::SessionReset { session, .. }
        | HostResult::SessionDeleted { session, .. } => {
            session.connection = connection.into();
        }
        HostResult::HostStatus { .. } => {}
    }
    result
}

fn control_error_code(code: crate::control_plane::ControlErrorCode) -> &'static str {
    use crate::control_plane::ControlErrorCode::*;
    match code {
        UnsupportedVersion => "unsupported_version",
        MalformedRequest => "malformed_request",
        UnknownMethod => "unknown_method",
        InvalidRequest => "invalid_request",
        Validation => "validation",
        NotFound => "not_found",
        Conflict => "conflict",
        InUse => "in_use",
        Unsupported => "unsupported",
        AuthenticationFailed => "authentication",
        Unavailable => "unavailable",
        Timeout => "timeout",
        InternalError => "internal_error",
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
        auto_forward_ports: false,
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

#[cfg(unix)]
fn transport_error_code(kind: crate::remote::TransportErrorKind) -> &'static str {
    use crate::remote::TransportErrorKind::*;
    match kind {
        Unavailable => "unavailable",
        Authentication => "authentication",
        Connection => "connection",
        Protocol => "protocol",
        Bounds => "bounds",
        HelperFailure => "helper_failure",
        Unsupported => "unsupported",
        Cancelled => "cancelled",
        Timeout => "timeout",
    }
}

fn response_id(response: &HostControlResponse) -> &str {
    match response {
        HostControlResponse::Success { id, .. } | HostControlResponse::Error { id, .. } => id,
    }
}

#[cfg(unix)]
fn decode_check(
    connection: ConnectionRecord,
    bytes: &[u8],
    expected_id: &str,
) -> ConnectionReadiness {
    match serde_json::from_slice::<HostControlResponse>(bytes) {
        Ok(HostControlResponse::Success {
            version,
            id,
            result:
                HostResult::HostStatus {
                    axis_version,
                    protocol_version,
                    ..
                },
        }) if id == expected_id
            && version == HOST_CONTROL_PROTOCOL_VERSION
            && protocol_version == HOST_CONTROL_PROTOCOL_VERSION =>
        {
            ConnectionReadiness {
                connection,
                ready: true,
                axis_version: Some(axis_version),
                error: None,
            }
        }
        Ok(response) if response_id(&response) != expected_id => failed(
            connection,
            "protocol",
            "remote host control response correlation ID did not match request",
        ),
        Ok(HostControlResponse::Error { error, .. }) => {
            failed(connection, "remote_error", error.message)
        }
        Ok(_) => failed(
            connection,
            "protocol",
            "remote host returned an incompatible response",
        ),
        Err(error) => failed(
            connection,
            "protocol",
            format!("could not decode remote response: {error}"),
        ),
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
                        auto_forward_ports: false,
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
                auto_forward_ports: false,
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
                auto_forward_ports: false,
            }]
        );
        assert_eq!(
            service.default_session("local").unwrap(),
            crate::session::DEFAULT_SESSION_NAME
        );
    }

    #[test]
    fn local_default_runtime_uses_the_root_session_socket() {
        let service = ConnectionService::from_config(&crate::config::Config::default()).unwrap();
        let default = service
            .runtime_api("local", crate::session::DEFAULT_SESSION_NAME)
            .unwrap();
        assert_eq!(default.client.socket_path(), crate::api::socket_path());

        let named = service.runtime_api("local", "work").unwrap();
        assert_eq!(
            named.client.socket_path(),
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

    #[cfg(unix)]
    #[test]
    fn fleet_targets_prefer_configured_transport_and_fall_back_to_openssh() {
        let service = service();
        assert!(matches!(
            service.fleet_connection_config("mesh"),
            ConnectionConfig::Remote {
                transport: ConfigTransport::Netbird,
                ..
            }
        ));
        assert!(matches!(
            service.fleet_connection_config("raw.example"),
            ConnectionConfig::Remote {
                transport: ConfigTransport::Openssh,
                target,
                ..
            } if target == "raw.example"
        ));
    }

    #[cfg(unix)]
    #[test]
    fn check_uses_host_control_protocol_not_axis_semver_for_readiness() {
        let response = |protocol_version| HostControlResponse::Success {
            version: HOST_CONTROL_PROTOCOL_VERSION,
            id: "connection-check".into(),
            result: HostResult::HostStatus {
                axis_version: "99.0.0".into(),
                protocol_version,
                executable: "axis".into(),
                capabilities: Default::default(),
            },
        };

        let compatible = response(HOST_CONTROL_PROTOCOL_VERSION);
        let readiness = decode_check(
            service().show("mesh").unwrap(),
            &serde_json::to_vec(&compatible).unwrap(),
            "connection-check",
        );
        assert!(readiness.ready);
        assert_eq!(readiness.axis_version.as_deref(), Some("99.0.0"));

        let incompatible = response(HOST_CONTROL_PROTOCOL_VERSION + 1);
        let readiness = decode_check(
            service().show("mesh").unwrap(),
            &serde_json::to_vec(&incompatible).unwrap(),
            "connection-check",
        );
        assert!(!readiness.ready);
        assert_eq!(readiness.error.unwrap().code, "protocol");
    }

    #[cfg(unix)]
    #[test]
    fn check_rejects_mismatched_response_correlation_id() {
        let response = HostControlResponse::Success {
            version: HOST_CONTROL_PROTOCOL_VERSION,
            id: "wrong".into(),
            result: HostResult::HostStatus {
                axis_version: env!("CARGO_PKG_VERSION").into(),
                protocol_version: HOST_CONTROL_PROTOCOL_VERSION,
                executable: "axis".into(),
                capabilities: Default::default(),
            },
        };
        let readiness = decode_check(
            service().show("mesh").unwrap(),
            &serde_json::to_vec(&response).unwrap(),
            "connection-check",
        );
        assert_eq!(readiness.error.unwrap().code, "protocol");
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
    #[test]
    fn runtime_catalog_validates_local_identity_and_rewrites_connection() {
        let projection = |connection: &str, workspace_id: &str| HostResult::SessionCatalog {
            sessions: vec![crate::control_plane::SessionRuntimeProjection {
                session: crate::control_plane::SessionRef {
                    connection: connection.into(),
                    session: "main".into(),
                },
                workspaces: vec![crate::control_plane::SessionWorkspaceProjection {
                    workspace_id: workspace_id.into(),
                    label: "workspace".into(),
                    focused: false,
                    agent_status: crate::api::schema::AgentStatus::Idle,
                }],
                activities: Vec::new(),
            }],
        };

        assert_eq!(
            validate_host_local_result(&projection("mesh", "workspace"))
                .unwrap_err()
                .code,
            "protocol"
        );
        assert_eq!(
            validate_host_local_result(&projection("local", "bad\nid"))
                .unwrap_err()
                .code,
            "protocol"
        );
        let rewritten = rewrite_result_connection(projection("local", "workspace"), "mesh");
        assert!(
            matches!(rewritten, HostResult::SessionCatalog { sessions } if sessions[0].session.connection == "mesh")
        );
    }
}
