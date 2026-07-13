use super::*;

fn collection_rejected(
    request_id: Option<&String>,
    respond_to: Option<&std::sync::mpsc::Sender<String>>,
    message: String,
) -> Result<bool, String> {
    if let (Some(id), Some(respond_to)) = (request_id, respond_to) {
        let _ = respond_to.send(encode_error(
            id.clone(),
            "workspace_collection_refused",
            message.clone(),
        ));
    }
    Err(message)
}

impl App {
    pub(crate) fn start_workspace_collection(
        &mut self,
        request_id: Option<String>,
        respond_to: Option<std::sync::mpsc::Sender<String>>,
        target: crate::api::schema::WorkspaceTarget,
        trigger: &'static str,
    ) -> Result<bool, String> {
        let Some(index) = self.parse_workspace_id(&target.workspace_id) else {
            return collection_rejected(
                request_id.as_ref(),
                respond_to.as_ref(),
                format!("workspace not found: {}", target.workspace_id),
            );
        };
        let workspace_id = self.state.workspaces[index].id.clone();
        let cwd = self.state.workspaces[index].identity_cwd.clone();
        let now = crate::workspace_lifecycle::unix_now();
        let lifecycle = crate::workspace_lifecycle::state(&workspace_id, now);
        if lifecycle.pinned {
            return collection_rejected(
                request_id.as_ref(),
                respond_to.as_ref(),
                "pinned workspace cannot be collected".into(),
            );
        }
        if lifecycle.phase != crate::workspace_lifecycle::LifecyclePhase::Eligible {
            return collection_rejected(
                request_id.as_ref(),
                respond_to.as_ref(),
                "workspace is not eligible for collection".into(),
            );
        }
        if self
            .workspace_collections_in_flight
            .contains_key(&workspace_id)
        {
            return collection_rejected(
                request_id.as_ref(),
                respond_to.as_ref(),
                "workspace collection is already in progress".into(),
            );
        }
        let Some(expected_lifecycle) =
            crate::workspace_lifecycle::update(&workspace_id, |state, _| {
                state.phase = crate::workspace_lifecycle::LifecyclePhase::Collecting
            })
        else {
            return collection_rejected(
                request_id.as_ref(),
                respond_to.as_ref(),
                "workspace lifecycle state is unavailable".into(),
            );
        };
        self.emit_lifecycle_event(
            &workspace_id,
            lifecycle.phase,
            expected_lifecycle.clone(),
            trigger,
        );
        let permit = std::sync::Arc::new(crate::workspace_lifecycle::CollectionPermit::pending());
        self.workspace_collections_in_flight
            .insert(workspace_id.clone(), permit.clone());
        let event_tx = self.event_tx.clone();
        std::thread::spawn(move || {
            let outcome = match crate::workspace_lifecycle::inspect_git_fresh(&cwd) {
                crate::workspace_lifecycle::GitPreservation::Preserve(reason) => {
                    crate::events::WorkspaceCollectionOutcome::Preserved(reason)
                }
                crate::workspace_lifecycle::GitPreservation::Clean => {
                    if !crate::workspace_lifecycle::claim_collection(
                        &workspace_id,
                        &permit,
                        &expected_lifecycle,
                        crate::workspace_lifecycle::unix_now(),
                    ) {
                        crate::events::WorkspaceCollectionOutcome::Preserved(
                            "workspace changed while collection was pending".into(),
                        )
                    } else {
                        match crate::platform::stop_workspace(&workspace_id) {
                            Ok(()) => crate::events::WorkspaceCollectionOutcome::Stopped,
                            Err(error) => crate::events::WorkspaceCollectionOutcome::Failed(error),
                        }
                    }
                }
            };
            let _ = event_tx.blocking_send(crate::events::AppEvent::WorkspaceCollectionFinished(
                Box::new(crate::events::WorkspaceCollectionResult {
                    workspace_id,
                    expected_lifecycle,
                    now,
                    trigger,
                    request_id,
                    respond_to,
                    outcome,
                }),
            ));
        });
        self.state.mark_session_dirty();
        Ok(true)
    }

    pub(crate) fn finish_workspace_collection(
        &mut self,
        result: crate::events::WorkspaceCollectionResult,
    ) {
        use crate::events::WorkspaceCollectionOutcome;

        let permit = self
            .workspace_collections_in_flight
            .remove(&result.workspace_id);
        let current = crate::workspace_lifecycle::update(&result.workspace_id, |_, _| {});
        if permit.as_ref().is_none_or(|permit| permit.is_cancelled())
            || current.as_ref() != Some(&result.expected_lifecycle)
        {
            if let (Some(respond_to), Some(id)) = (result.respond_to, result.request_id) {
                let _ = respond_to.send(encode_error(
                    id,
                    "workspace_collection_refused",
                    "workspace changed while collection was pending",
                ));
            }
            return;
        }
        let response = match result.outcome {
            WorkspaceCollectionOutcome::Stopped => {
                if let Some(state) =
                    crate::workspace_lifecycle::update(&result.workspace_id, |state, _| {
                        state.phase = crate::workspace_lifecycle::LifecyclePhase::Stopped;
                        state.deadline_unix = None;
                    })
                {
                    self.emit_lifecycle_event(
                        &result.workspace_id,
                        crate::workspace_lifecycle::LifecyclePhase::Collecting,
                        state,
                        "collected",
                    );
                }
                self.clear_lifecycle_attention(&result.workspace_id);
                result
                    .request_id
                    .as_ref()
                    .map(|id| encode_success(id.clone(), crate::api::schema::ResponseResult::Ok {}))
            }
            WorkspaceCollectionOutcome::Preserved(reason) => {
                if let Some(state) =
                    crate::workspace_lifecycle::update(&result.workspace_id, |state, _| {
                        state.preserve(result.now, reason.clone())
                    })
                {
                    self.emit_lifecycle_event(
                        &result.workspace_id,
                        crate::workspace_lifecycle::LifecyclePhase::Collecting,
                        state,
                        result.trigger,
                    );
                }
                self.raise_lifecycle_attention(
                    &result.workspace_id,
                    result.now,
                    "Workspace preserved",
                    &reason,
                );
                result
                    .request_id
                    .as_ref()
                    .map(|id| encode_error(id.clone(), "workspace_preserved", reason))
            }
            WorkspaceCollectionOutcome::Failed(error) => {
                let reason = format!("collection failed: {error}");
                if let Some(state) =
                    crate::workspace_lifecycle::update(&result.workspace_id, |state, _| {
                        state.preserve(result.now, reason.clone())
                    })
                {
                    self.emit_lifecycle_event(
                        &result.workspace_id,
                        crate::workspace_lifecycle::LifecyclePhase::Collecting,
                        state,
                        "collection_failed",
                    );
                }
                self.raise_lifecycle_attention(
                    &result.workspace_id,
                    result.now,
                    "Workspace collection failed",
                    &reason,
                );
                result
                    .request_id
                    .as_ref()
                    .map(|id| encode_error(id.clone(), "workspace_collection_failed", reason))
            }
        };
        if let (Some(respond_to), Some(response)) = (result.respond_to, response) {
            let _ = respond_to.send(response);
        }
        self.state.mark_session_dirty();
    }

    pub(crate) fn tick_workspace_lifecycle(&mut self, now: u64) -> bool {
        crate::workspace_lifecycle::synchronize_live(
            self.state
                .workspaces
                .iter()
                .map(|workspace| workspace.id.clone()),
            now,
        );
        if !crate::platform::workspace_lifecycle_enabled() {
            let orphaned = self
                .state
                .workspaces
                .iter()
                .filter(|workspace| {
                    crate::workspace_lifecycle::state(&workspace.id, now).phase
                        == crate::workspace_lifecycle::LifecyclePhase::PreservedOrphan
                })
                .map(|workspace| workspace.id.clone())
                .collect::<Vec<_>>();
            for workspace_id in &orphaned {
                self.raise_orphan_attention(workspace_id, now);
            }
            return !orphaned.is_empty();
        }
        let workspaces = self
            .state
            .workspaces
            .iter()
            .enumerate()
            .map(|(index, workspace)| {
                (
                    workspace.id.clone(),
                    workspace.identity_cwd.clone(),
                    matches!(
                        self.workspace_info(index).agent_status,
                        crate::api::schema::AgentStatus::Working
                            | crate::api::schema::AgentStatus::Blocked
                    ),
                )
            })
            .collect::<Vec<_>>();
        let mut changed = false;
        for (workspace_id, cwd, active_agent) in workspaces {
            let _ = crate::workspace_lifecycle::state(&workspace_id, now);
            let before_state = crate::workspace_lifecycle::state(&workspace_id, now);
            if before_state.phase == crate::workspace_lifecycle::LifecyclePhase::PreservedOrphan {
                self.raise_orphan_attention(&workspace_id, now);
                changed = true;
                continue;
            }
            let mut transitions = Vec::new();
            if active_agent && !self.cancel_workspace_collection(&workspace_id) {
                continue;
            }
            let after_state = crate::workspace_lifecycle::update(&workspace_id, |state, policy| {
                transitions = state.reconcile(now, policy, active_agent);
            })
            .unwrap_or_else(|| before_state.clone());
            let after = after_state.phase;
            if !transitions.is_empty() {
                changed = true;
                self.state.mark_session_dirty();
                let mut from = before_state.phase;
                for transition in transitions {
                    let to = transition.phase;
                    self.emit_lifecycle_event(
                        &workspace_id,
                        from,
                        transition,
                        if active_agent {
                            "active_agent"
                        } else {
                            "deadline"
                        },
                    );
                    from = to;
                }
            }
            if active_agent {
                self.clear_lifecycle_attention(&workspace_id);
            }
            if after == crate::workspace_lifecycle::LifecyclePhase::Warning {
                self.raise_lifecycle_attention(
                    &workspace_id,
                    now,
                    "Workspace collection warning",
                    "Pin or extend this workspace to keep its processes running.",
                );
            }
            if after == crate::workspace_lifecycle::LifecyclePhase::Eligible {
                let _ = cwd;
                changed |= self
                    .start_workspace_collection(
                        None,
                        None,
                        crate::api::schema::WorkspaceTarget {
                            workspace_id: workspace_id.clone(),
                        },
                        "automatic_collect",
                    )
                    .unwrap_or(false);
            }
        }
        changed
    }
    pub(crate) fn renew_workspace_lifecycle(
        &mut self,
        workspace_id: &str,
        now: u64,
        reason: &str,
    ) -> bool {
        if !self.cancel_workspace_collection(workspace_id) {
            return false;
        }
        let before = crate::workspace_lifecycle::state(workspace_id, now);
        let after = crate::workspace_lifecycle::update(workspace_id, |state, policy| {
            state.renew(now, policy)
        });
        if before.phase != crate::workspace_lifecycle::LifecyclePhase::PreservedOrphan {
            self.clear_lifecycle_attention(workspace_id);
        }
        if let Some(after) = after.filter(|after| *after != before) {
            if after.phase != before.phase
                || after.preservation_reason != before.preservation_reason
            {
                self.emit_lifecycle_event(workspace_id, before.phase, after, reason);
            }
            self.state.mark_session_dirty();
        }
        true
    }
    pub(super) fn cancel_workspace_collection(&self, workspace_id: &str) -> bool {
        self.workspace_collections_in_flight
            .get(workspace_id)
            .is_none_or(|permit| permit.cancel())
    }

    pub(super) fn emit_lifecycle_event(
        &mut self,
        workspace_id: &str,
        from: crate::workspace_lifecycle::LifecyclePhase,
        lifecycle: crate::workspace_lifecycle::WorkspaceLifecycle,
        reason: &str,
    ) {
        self.emit_event(EventEnvelope {
            event: EventKind::WorkspaceLifecycleChanged,
            data: EventData::WorkspaceLifecycleChanged {
                workspace_id: workspace_id.into(),
                from,
                lifecycle,
                reason: reason.into(),
            },
        });
    }
    pub(super) fn clear_lifecycle_attention(&mut self, workspace_id: &str) {
        if let Ok(Some(item)) = self
            .state
            .attention
            .clear("workspace_lifecycle", workspace_id)
        {
            self.emit_event(EventEnvelope {
                event: EventKind::AttentionCleared,
                data: EventData::AttentionCleared { item },
            });
        }
    }
    fn raise_orphan_attention(&mut self, workspace_id: &str, now: u64) {
        self.raise_lifecycle_attention(
            workspace_id,
            now,
            "Populated orphan requires explicit stop",
            "Axis preserved a validated populated process group. Stop it explicitly after confirming the workspace identity; it will never be collected automatically.",
        );
    }
    pub(super) fn raise_lifecycle_attention(
        &mut self,
        workspace_id: &str,
        now: u64,
        title: &str,
        body: &str,
    ) {
        if let Ok(result) = self.state.attention.raise(
            crate::attention::AttentionInput {
                source: "workspace_lifecycle".into(),
                key: workspace_id.into(),
                title: title.into(),
                body: Some(body.into()),
                severity: crate::attention::AttentionSeverity::Warning,
            },
            crate::attention::AttentionTarget {
                workspace_id: Some(workspace_id.into()),
                ..Default::default()
            },
            now.saturating_mul(1000),
        ) {
            self.emit_event(EventEnvelope {
                event: if result.created {
                    EventKind::AttentionRaised
                } else {
                    EventKind::AttentionUpdated
                },
                data: if result.created {
                    EventData::AttentionRaised { item: result.item }
                } else {
                    EventData::AttentionUpdated { item: result.item }
                },
            });
        }
    }
}
