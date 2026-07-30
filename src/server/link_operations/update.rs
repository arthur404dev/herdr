use super::ScheduledOperation;
use crate::protocol::axis_link_v1::{
    generated::{self, operation_arguments, operation_result, OperationCode, Role, UpdateChannel},
    runtime::{ServiceCompletion, ServiceResult},
};

pub(super) fn handles(code: OperationCode) -> bool {
    matches!(
        code,
        OperationCode::OperationUpdateStage | OperationCode::OperationUpdateActivateRequest
    )
}

pub(super) fn dispatch(
    server: &mut crate::server::headless::HeadlessServer,
    operation: ScheduledOperation,
) -> ServiceResult {
    match operation.operation {
        OperationCode::OperationUpdateStage => stage(server, operation),
        OperationCode::OperationUpdateActivateRequest => activate(server, operation),
        _ => Err(generated::ErrorCode::UnsupportedOperation),
    }
}

fn stage(
    server: &mut crate::server::headless::HeadlessServer,
    operation: ScheduledOperation,
) -> ServiceResult {
    if !matches!(
        operation.context.authority.role,
        Role::FullApp | Role::Automation
    ) {
        return Err(generated::ErrorCode::PermissionDenied);
    }
    let channel = validate_stage_request(operation.arguments)?;
    let attachment_id = operation.context.authority.attachment_id;

    // Claim while holding the runtime lock, then do durable coordinator work lock-free.
    let artifact = server
        .claim_finalized_update(attachment_id, channel)
        .map_err(runtime_error)?;
    let object_id = artifact.receiver_object_id.clone();
    let result = (|| {
        if artifact.identity.channel != channel as i32
            || artifact.identity.object_id != artifact.sender_object_id
            || artifact.identity.artifact_sha256 != artifact.sha256
            || artifact.declared_size == 0
        {
            return Err(generated::ErrorCode::IntegrityFailed);
        }
        let durable = {
            let coordinator = server
                .update_coordinator_mut()
                .ok_or(generated::ErrorCode::Unavailable)?;
            coordinator
                .admit_sequence(channel, artifact.identity.anti_rollback_sequence)
                .map_err(map_update_error)?;
            coordinator
                .import_verified_artifact(
                    &artifact.export_path,
                    object_id.clone(),
                    &attachment_id,
                    artifact.signed_manifest,
                    artifact.identity,
                    artifact.declared_size,
                    &artifact.sha256,
                )
                .map_err(map_update_error)?
        };
        // Generic stream storage is only the verified ingress boundary. The
        // coordinator copy is durable now, so release the transient object.
        server.release_finalized_update(attachment_id, &object_id);
        let staged = generated::StagedObject {
            object_id: durable.identity.object_id,
            declared_size: durable.declared_size,
            received_size: durable.declared_size,
            sha256: durable.artifact_sha256,
            media_type: "application/vnd.axis.update".into(),
            finalized: true,
        };
        Ok(ServiceCompletion::result(generated::OperationResult {
            code: generated::ResultCode::ResultStagedObject as i32,
            value: Some(operation_result::Value::StagedObject(staged)),
        }))
    })();
    if result.is_err() {
        server.release_finalized_update(attachment_id, &object_id);
    }
    result
}

fn activate(
    server: &mut crate::server::headless::HeadlessServer,
    operation: ScheduledOperation,
) -> ServiceResult {
    if !matches!(
        operation.context.authority.role,
        Role::FullApp | Role::Automation
    ) {
        return Err(generated::ErrorCode::PermissionDenied);
    }
    let (object_id, sequence, channel) = validate_activate_request(operation.arguments)?;
    let transaction = server.begin_update_activation(
        operation.key,
        operation.context.authority.attachment_id,
        operation.context.authority.role,
        &object_id,
        sequence,
        channel,
    )?;
    Ok(ServiceCompletion::result(generated::OperationResult {
        code: generated::ResultCode::ResultUpdateTransaction as i32,
        value: Some(operation_result::Value::UpdateTransaction(transaction)),
    }))
}

fn validate_activate_request(
    arguments: generated::OperationArguments,
) -> Result<(String, u64, UpdateChannel), generated::ErrorCode> {
    let Some(operation_arguments::Value::Update(request)) = arguments.value else {
        return Err(generated::ErrorCode::InvalidArgument);
    };
    let object_id = request
        .staged_object_id
        .filter(|value| !value.is_empty())
        .ok_or(generated::ErrorCode::InvalidArgument)?;
    let sequence = request
        .anti_rollback_sequence
        .filter(|value| *value != 0)
        .ok_or(generated::ErrorCode::InvalidArgument)?;
    let channel = request
        .channel
        .and_then(|value| UpdateChannel::try_from(value).ok())
        .filter(|value| *value != UpdateChannel::Unspecified)
        .ok_or(generated::ErrorCode::InvalidArgument)?;
    Ok((object_id, sequence, channel))
}

fn validate_stage_request(
    arguments: generated::OperationArguments,
) -> Result<UpdateChannel, generated::ErrorCode> {
    let Some(operation_arguments::Value::Update(request)) = arguments.value else {
        return Err(generated::ErrorCode::InvalidArgument);
    };
    if request.staged_object_id.is_some() || request.anti_rollback_sequence.is_some() {
        return Err(generated::ErrorCode::InvalidArgument);
    }
    request
        .channel
        .and_then(|value| UpdateChannel::try_from(value).ok())
        .filter(|value| *value != UpdateChannel::Unspecified)
        .ok_or(generated::ErrorCode::InvalidArgument)
}

fn runtime_error(
    error: crate::protocol::axis_link_v1::runtime::RuntimeError,
) -> generated::ErrorCode {
    use crate::protocol::axis_link_v1::runtime::RuntimeError;
    match error {
        RuntimeError::InvalidArgument => generated::ErrorCode::InvalidArgument,
        RuntimeError::PermissionDenied => generated::ErrorCode::PermissionDenied,
        RuntimeError::ResourceExhausted => generated::ErrorCode::ResourceExhausted,
        RuntimeError::FailedPrecondition | RuntimeError::BaselineRequired => {
            generated::ErrorCode::FailedPrecondition
        }
        RuntimeError::Unavailable => generated::ErrorCode::Unavailable,
        RuntimeError::NotFound => generated::ErrorCode::NotFound,
        RuntimeError::State(_) => generated::ErrorCode::Internal,
    }
}

pub(crate) fn map_update_error(error: crate::server::update::UpdateError) -> generated::ErrorCode {
    match error {
        crate::server::update::UpdateError::RollbackRejected { .. } => {
            generated::ErrorCode::RollbackRejected
        }
        crate::server::update::UpdateError::Busy => generated::ErrorCode::Busy,
        crate::server::update::UpdateError::InvalidTransition
        | crate::server::update::UpdateError::MismatchedTransaction
        | crate::server::update::UpdateError::MismatchedPriorArtifact => {
            generated::ErrorCode::FailedPrecondition
        }
        crate::server::update::UpdateError::StagedArtifactLimit => {
            generated::ErrorCode::ResourceExhausted
        }
        crate::server::update::UpdateError::StagedArtifactNotFound => {
            generated::ErrorCode::NotFound
        }
        crate::server::update::UpdateError::CorruptJournal(_)
        | crate::server::update::UpdateError::InvalidRoot(_)
        | crate::server::update::UpdateError::InvalidStagedArtifact(_) => {
            generated::ErrorCode::IntegrityFailed
        }
        crate::server::update::UpdateError::Io(_) => generated::ErrorCode::Unavailable,
        #[cfg(not(unix))]
        crate::server::update::UpdateError::UnsupportedPlatform => {
            generated::ErrorCode::Unavailable
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn arguments(request: generated::UpdateRequest) -> generated::OperationArguments {
        generated::OperationArguments {
            value: Some(operation_arguments::Value::Update(request)),
        }
    }

    #[test]
    fn stage_requires_exact_update_arguments_and_specific_channel() {
        assert_eq!(
            validate_stage_request(generated::OperationArguments::default()),
            Err(generated::ErrorCode::InvalidArgument)
        );
        for request in [
            generated::UpdateRequest::default(),
            generated::UpdateRequest {
                channel: Some(UpdateChannel::Unspecified as i32),
                ..Default::default()
            },
            generated::UpdateRequest {
                staged_object_id: Some("sender-path-is-not-authority".into()),
                channel: Some(UpdateChannel::Stable as i32),
                ..Default::default()
            },
            generated::UpdateRequest {
                anti_rollback_sequence: Some(1),
                channel: Some(UpdateChannel::Stable as i32),
                ..Default::default()
            },
        ] {
            assert_eq!(
                validate_stage_request(arguments(request)),
                Err(generated::ErrorCode::InvalidArgument)
            );
        }
        assert_eq!(
            validate_stage_request(arguments(generated::UpdateRequest {
                channel: Some(UpdateChannel::Preview as i32),
                ..Default::default()
            })),
            Ok(UpdateChannel::Preview)
        );
    }

    #[test]
    fn activate_requires_all_exact_identity_fields() {
        assert!(handles(OperationCode::OperationUpdateActivateRequest));
        for request in [
            generated::UpdateRequest::default(),
            generated::UpdateRequest {
                staged_object_id: Some(String::new()),
                anti_rollback_sequence: Some(1),
                channel: Some(UpdateChannel::Stable as i32),
            },
            generated::UpdateRequest {
                staged_object_id: Some("object".into()),
                anti_rollback_sequence: Some(0),
                channel: Some(UpdateChannel::Stable as i32),
            },
        ] {
            assert_eq!(
                validate_activate_request(arguments(request)),
                Err(generated::ErrorCode::InvalidArgument)
            );
        }
        assert_eq!(
            validate_activate_request(arguments(generated::UpdateRequest {
                staged_object_id: Some("object".into()),
                anti_rollback_sequence: Some(7),
                channel: Some(UpdateChannel::Preview as i32),
            })),
            Ok(("object".into(), 7, UpdateChannel::Preview))
        );
    }
}
