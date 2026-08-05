use std::sync::Arc;

use tokio::sync::mpsc;

use crate::protocol::axis_link_v1::{
    generated::{self, OperationCode},
    operation::{metadata, MutationPolicy},
    runtime::{OperationKey, OperationService, RequestContext, ServiceDispatch, ServiceResult},
};

mod agent;
mod effects;
mod layout;
mod pane_geometry;
mod pane_input;
mod pane_io;
mod pane_mutation;
mod pane_query;
mod pane_structure;
mod plugin_actions;
mod plugin_management;
mod plugin_pane;
mod port;
mod session;
mod tab;
mod update;
mod workspace_core;
mod worktree;
pub(crate) mod worktree_deferred;

pub(crate) struct ScheduledOperation {
    pub key: OperationKey,
    pub context: RequestContext,
    pub operation: OperationCode,
    pub arguments: generated::OperationArguments,
}

pub(crate) enum DeferredOperation {
    Worktree(std::sync::mpsc::Receiver<crate::events::DeferredWorktreeResponse>),
    Link(std::sync::mpsc::Receiver<ServiceResult>),
}

impl DeferredOperation {
    pub(crate) fn try_recv(&self) -> Result<ServiceResult, std::sync::mpsc::TryRecvError> {
        match self {
            Self::Worktree(response) => response
                .try_recv()
                .map(worktree_deferred::complete_response),
            Self::Link(response) => response.try_recv(),
        }
    }
}

pub(crate) enum OperationDispatch {
    Complete(Box<ServiceResult>),
    Deferred(DeferredOperation),
    AwaitingClientEffect,
}

pub(crate) struct HeadlessOperationService {
    sender: mpsc::Sender<ScheduledOperation>,
}

impl HeadlessOperationService {
    pub(crate) fn new(sender: mpsc::Sender<ScheduledOperation>) -> Arc<Self> {
        Arc::new(Self { sender })
    }
}

impl OperationService for HeadlessOperationService {
    fn handle_operation(
        &self,
        context: &RequestContext,
        operation: OperationCode,
        arguments: generated::OperationArguments,
    ) -> ServiceDispatch {
        let key = OperationKey {
            attachment_id: context.authority.attachment_id,
            request_id: context.request_id,
        };
        let scheduled = ScheduledOperation {
            key,
            context: context.clone(),
            operation,
            arguments,
        };
        match self.sender.try_send(scheduled) {
            Ok(()) => Ok(crate::protocol::axis_link_v1::runtime::ServiceCompletion::scheduled(key)),
            Err(mpsc::error::TrySendError::Full(_)) => Err(generated::ErrorCode::ResourceExhausted),
            Err(mpsc::error::TrySendError::Closed(_)) => Err(generated::ErrorCode::Unavailable),
        }
    }
}

pub(crate) fn dispatch(
    server: &mut super::headless::HeadlessServer,
    operation: ScheduledOperation,
) -> OperationDispatch {
    let code = operation.operation;
    let mut result = if agent::handles(code) {
        OperationDispatch::Complete(Box::new(agent::dispatch(server, operation)))
    } else if pane_query::handles(code) {
        OperationDispatch::Complete(Box::new(pane_query::dispatch(server, operation)))
    } else if pane_mutation::handles(code) {
        OperationDispatch::Complete(Box::new(pane_mutation::dispatch(server, operation)))
    } else if pane_geometry::handles(code) {
        OperationDispatch::Complete(Box::new(pane_geometry::dispatch(server, operation)))
    } else if pane_structure::handles(code) {
        OperationDispatch::Complete(Box::new(pane_structure::dispatch(server, operation)))
    } else if pane_input::handles(code) {
        OperationDispatch::Complete(Box::new(pane_input::dispatch(server, operation)))
    } else if pane_io::handles(code) {
        OperationDispatch::Complete(Box::new(pane_io::dispatch(server, operation)))
    } else if layout::handles(code) {
        OperationDispatch::Complete(Box::new(layout::dispatch(server, operation)))
    } else if worktree_deferred::handles(code) {
        worktree_deferred::dispatch(server, operation)
    } else if worktree::handles(code) {
        OperationDispatch::Complete(Box::new(worktree::dispatch(server, operation)))
    } else if tab::handles(code) {
        OperationDispatch::Complete(Box::new(tab::dispatch(server, operation)))
    } else if workspace_core::handles(code) {
        OperationDispatch::Complete(Box::new(workspace_core::dispatch(server, operation)))
    } else if session::handles(code) {
        session::dispatch(server, operation)
    } else if port::handles(code) {
        OperationDispatch::Complete(Box::new(port::dispatch(server, operation)))
    } else if update::handles(code) {
        OperationDispatch::Complete(Box::new(update::dispatch(server, operation)))
    } else if plugin_management::handles(code) {
        OperationDispatch::Complete(Box::new(plugin_management::dispatch(server, operation)))
    } else if plugin_actions::handles(code) {
        OperationDispatch::Complete(Box::new(plugin_actions::dispatch(server, operation)))
    } else if plugin_pane::handles(code) {
        OperationDispatch::Complete(Box::new(plugin_pane::dispatch(server, operation)))
    } else if effects::handles(code) {
        effects::dispatch(server, operation)
    } else {
        OperationDispatch::Complete(Box::new(Err(generated::ErrorCode::UnsupportedOperation)))
    };
    if let OperationDispatch::Complete(completion) = &mut result {
        if let Ok(completion) = completion.as_mut() {
            if metadata(code).is_some_and(|meta| meta.mutation == MutationPolicy::Required)
                && completion.mutation.is_none()
            {
                completion.mark_owner_reconciled();
            }
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn owner_count(code: OperationCode) -> usize {
        let runtime_owned = matches!(
            crate::protocol::axis_link_v1::runtime::OperationHandlers.path(code),
            Some(
                crate::protocol::axis_link_v1::runtime::HandlerPath::RuntimeQuery
                    | crate::protocol::axis_link_v1::runtime::HandlerPath::StateMutation
            )
        );
        [
            agent::handles(code),
            effects::handles(code),
            layout::handles(code),
            pane_geometry::handles(code),
            pane_input::handles(code),
            pane_io::handles(code),
            pane_mutation::handles(code),
            pane_query::handles(code),
            pane_structure::handles(code),
            plugin_actions::handles(code),
            plugin_management::handles(code),
            plugin_pane::handles(code),
            port::handles(code),
            session::handles(code),
            tab::handles(code),
            update::handles(code),
            workspace_core::handles(code),
            worktree::handles(code),
            worktree_deferred::handles(code),
        ]
        .into_iter()
        .filter(|owned| *owned)
        .count()
            + usize::from(runtime_owned)
    }

    #[test]
    fn every_registered_operation_has_exactly_one_typed_owner() {
        let invalid = crate::protocol::axis_link_v1::operation::OPERATIONS
            .iter()
            .filter_map(|metadata| {
                let owners = owner_count(metadata.operation);
                (owners != 1).then_some((metadata.operation, owners))
            })
            .collect::<Vec<_>>();
        let runtime_state_mutations = crate::protocol::axis_link_v1::operation::OPERATIONS
            .iter()
            .filter(|metadata| {
                matches!(
                    crate::protocol::axis_link_v1::runtime::OperationHandlers
                        .path(metadata.operation),
                    Some(crate::protocol::axis_link_v1::runtime::HandlerPath::StateMutation)
                )
            })
            .map(|metadata| metadata.operation)
            .collect::<Vec<_>>();
        assert!(invalid.is_empty(), "invalid operation owners: {invalid:?}");
        assert!(
            runtime_state_mutations.is_empty(),
            "App mutations must stay on the server owner thread: {runtime_state_mutations:?}"
        );
        assert_eq!(owner_count(OperationCode::OperationUnspecified), 0);
    }
}
