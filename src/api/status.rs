use std::io;
use std::path::Path;
use std::time::Duration;

use crate::protocol::axis_link_v1::generated::{
    Capability, Pong, ProductIdentity, Role, ServerHello,
};

#[derive(Debug, Clone, PartialEq)]
pub struct RuntimeStatus {
    pub product: ProductIdentity,
    pub process_epoch: Vec<u8>,
    pub session_id: String,
    pub pong: Pong,
    pub role: Role,
    pub capabilities: Vec<Capability>,
}

impl RuntimeStatus {
    fn from_hello(hello: &ServerHello, pong: Pong) -> io::Result<Self> {
        Ok(Self {
            product: hello.product.clone().ok_or_else(|| {
                io::Error::other("Axis Link ServerHello omitted product identity")
            })?,
            process_epoch: hello.process_epoch.clone(),
            session_id: hello.session_id.clone(),
            pong,
            role: Role::try_from(hello.role)
                .map_err(|_| io::Error::other("Axis Link returned an invalid role"))?,
            capabilities: hello
                .granted_capabilities
                .iter()
                .map(|value| Capability::try_from(*value))
                .collect::<Result<Vec<_>, _>>()
                .map_err(|_| io::Error::other("Axis Link returned an invalid capability"))?,
        })
    }
}

pub fn read_runtime_status_at(
    socket_path: &Path,
    timeout: Duration,
) -> io::Result<Option<RuntimeStatus>> {
    if !socket_path.exists() {
        return Ok(None);
    }
    let mut client =
        crate::protocol::axis_link_v1::automation_client::AutomationClient::connect_at(socket_path)
            .map_err(|error| match error {
                crate::protocol::axis_link_v1::automation_client::AutomationClientError::Io(
                    error,
                ) => error,
                error => io::Error::other(error),
            })?;
    let hello = client.server_hello().clone();
    let pong = match client.ping(timeout) {
        Ok(pong) => pong,
        Err(crate::protocol::axis_link_v1::automation_client::AutomationClientError::Io(error))
            if matches!(
                error.kind(),
                io::ErrorKind::ConnectionRefused
                    | io::ErrorKind::NotFound
                    | io::ErrorKind::TimedOut
            ) =>
        {
            return Ok(None)
        }
        Err(error) => return Err(io::Error::other(error)),
    };
    RuntimeStatus::from_hello(&hello, pong).map(Some)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runtime_status_preserves_typed_server_identity_and_protocol_range() {
        let hello = ServerHello {
            product: Some(ProductIdentity {
                version: "0.8.0".into(),
                build_id: "preview.42".into(),
                target_triple: "x86_64-unknown-linux-gnu".into(),
                channel: "preview".into(),
                protocol_major_min: 1,
                protocol_major_max: 2,
                protocol_minor_max: 7,
            }),
            process_epoch: vec![3; 16],
            session_id: "work".into(),
            role: Role::Automation as i32,
            granted_capabilities: vec![
                Capability::RuntimeQuery as i32,
                Capability::SessionManage as i32,
            ],
            ..Default::default()
        };
        let status = RuntimeStatus::from_hello(&hello, Pong { token: 9 }).unwrap();

        assert_eq!(status.product.version, "0.8.0");
        assert_eq!(
            (
                status.product.protocol_major_min,
                status.product.protocol_major_max
            ),
            (1, 2)
        );
        assert_eq!(status.process_epoch, vec![3; 16]);
        assert_eq!(status.session_id, "work");
        assert_eq!(status.pong.token, 9);
        assert_eq!(status.role, Role::Automation);
        assert_eq!(
            status.capabilities,
            vec![Capability::RuntimeQuery, Capability::SessionManage]
        );
    }
}
