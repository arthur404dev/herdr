use super::ScheduledOperation;
use crate::protocol::axis_link_v1::{
    generated::{self, operation_arguments, operation_result, snapshot, OperationCode, ResultCode},
    runtime::{ServiceCompletion, ServiceResult},
};

const OPERATIONS: &[OperationCode] = &[
    OperationCode::OperationPortPublish,
    OperationCode::OperationPortUnpublish,
    OperationCode::OperationPortList,
    OperationCode::OperationPortMappings,
];

pub(super) fn handles(operation: OperationCode) -> bool {
    OPERATIONS.contains(&operation)
}

pub(super) fn dispatch(
    server: &mut crate::server::headless::HeadlessServer,
    operation: ScheduledOperation,
) -> ServiceResult {
    match operation.operation {
        OperationCode::OperationPortList => catalog(server),
        OperationCode::OperationPortMappings => mappings(server),
        OperationCode::OperationPortPublish => publish(server, operation),
        OperationCode::OperationPortUnpublish => unpublish(server, operation),
        _ => Err(generated::ErrorCode::UnsupportedOperation),
    }
}

fn catalog(server: &crate::server::headless::HeadlessServer) -> ServiceResult {
    let snapshot = server
        .link_snapshot(generated::Domain::PortCatalog)
        .map_err(runtime_error)?;
    let Some(snapshot::Value::PortCatalog(catalog)) = snapshot.value else {
        return Err(generated::ErrorCode::Internal);
    };
    Ok(result(
        ResultCode::ResultPortCatalog,
        operation_result::Value::PortCatalog(catalog),
    ))
}

fn mappings(server: &crate::server::headless::HeadlessServer) -> ServiceResult {
    let lineage = server.link_server_instance_id().map_err(runtime_error)?;
    Ok(result(
        ResultCode::ResultPortMappings,
        operation_result::Value::PortMappings(crate::server::link_runtime_state::port_mappings(
            lineage,
        )),
    ))
}

fn publish(
    server: &mut crate::server::headless::HeadlessServer,
    operation: ScheduledOperation,
) -> ServiceResult {
    let key = operation.key;
    let Some(operation_arguments::Value::Port(arguments)) = operation.arguments.value else {
        return Err(generated::ErrorCode::InvalidArgument);
    };
    let Some(generated::port_operation::Action::Publish(publish)) = arguments.action else {
        return Err(generated::ErrorCode::InvalidArgument);
    };
    let address = publish
        .local_address
        .parse::<std::net::IpAddr>()
        .map_err(|_| generated::ErrorCode::InvalidArgument)?;
    if !address.is_loopback() {
        return Err(generated::ErrorCode::PermissionDenied);
    }
    let lineage = server.link_server_instance_id().map_err(runtime_error)?;
    let listener_id = crate::server::link_runtime_state::publish_port(lineage, &publish)?;
    if let Err(error) = server.link_register_port_mapping(key, listener_id.to_vec()) {
        let _ = crate::server::link_runtime_state::unpublish_port(lineage, &listener_id);
        return Err(error);
    }
    let mut mappings = crate::server::link_runtime_state::port_mappings(lineage);
    mappings.mappings.push(generated::PortMapping {
        listener_id: listener_id.to_vec(),
        requested_port: publish.port,
        family: publish.family,
        status: "published".into(),
        detail: None,
    });
    crate::server::link_runtime_state::replace_port_mappings(lineage, mappings);
    server
        .publish_link_runtime_state_if_changed()
        .map_err(runtime_error)?;
    Ok(result(
        ResultCode::ResultOk,
        operation_result::Value::Empty(Default::default()),
    ))
}

fn unpublish(
    server: &mut crate::server::headless::HeadlessServer,
    operation: ScheduledOperation,
) -> ServiceResult {
    let Some(operation_arguments::Value::Port(arguments)) = operation.arguments.value else {
        return Err(generated::ErrorCode::InvalidArgument);
    };
    let Some(generated::port_operation::Action::ListenerId(listener_id)) = arguments.action else {
        return Err(generated::ErrorCode::InvalidArgument);
    };
    let lineage = server.link_server_instance_id().map_err(runtime_error)?;
    crate::server::link_runtime_state::unpublish_port(lineage, &listener_id)?;
    server.link_forget_port_mapping(&listener_id);
    let mut mappings = crate::server::link_runtime_state::port_mappings(lineage);
    mappings
        .mappings
        .retain(|mapping| mapping.listener_id != listener_id);
    crate::server::link_runtime_state::replace_port_mappings(lineage, mappings);
    server
        .publish_link_runtime_state_if_changed()
        .map_err(runtime_error)?;
    Ok(result(
        ResultCode::ResultOk,
        operation_result::Value::Empty(Default::default()),
    ))
}

fn result(code: ResultCode, value: operation_result::Value) -> ServiceCompletion {
    ServiceCompletion::result(generated::OperationResult {
        code: code as i32,
        value: Some(value),
    })
}

fn runtime_error(
    error: crate::protocol::axis_link_v1::runtime::RuntimeError,
) -> generated::ErrorCode {
    match error {
        crate::protocol::axis_link_v1::runtime::RuntimeError::Unavailable => {
            generated::ErrorCode::Unavailable
        }
        _ => generated::ErrorCode::Internal,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn owns_exact_port_operations() {
        let owned = (1..=OperationCode::OperationPortMappings as i32)
            .filter_map(|value| OperationCode::try_from(value).ok())
            .filter(|code| handles(*code))
            .collect::<Vec<_>>();
        assert_eq!(owned, OPERATIONS);
        assert!(!handles(OperationCode::OperationPaneList));
    }
}
