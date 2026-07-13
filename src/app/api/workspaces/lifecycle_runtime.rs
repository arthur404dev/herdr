use super::*;

impl App {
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
                match crate::workspace_lifecycle::inspect_git_fresh(&cwd) {
                    crate::workspace_lifecycle::GitPreservation::Preserve(reason) => {
                        if let Some(state) =
                            crate::workspace_lifecycle::update(&workspace_id, |state, _| {
                                state.preserve(now, reason.clone())
                            })
                        {
                            self.emit_lifecycle_event(
                                &workspace_id,
                                crate::workspace_lifecycle::LifecyclePhase::Eligible,
                                state,
                                "automatic_collect_preserved",
                            );
                        }
                        self.raise_lifecycle_attention(
                            &workspace_id,
                            now,
                            "Workspace preserved",
                            &reason,
                        );
                    }
                    crate::workspace_lifecycle::GitPreservation::Clean => {
                        if let Some(state) =
                            crate::workspace_lifecycle::update(&workspace_id, |state, _| {
                                state.phase = crate::workspace_lifecycle::LifecyclePhase::Collecting
                            })
                        {
                            self.emit_lifecycle_event(
                                &workspace_id,
                                crate::workspace_lifecycle::LifecyclePhase::Eligible,
                                state,
                                "automatic_collect",
                            );
                        }
                        match crate::platform::stop_workspace(&workspace_id) {
                            Ok(()) => {
                                if let Some(state) =
                                    crate::workspace_lifecycle::update(&workspace_id, |state, _| {
                                        state.phase =
                                            crate::workspace_lifecycle::LifecyclePhase::Stopped;
                                        state.deadline_unix = None;
                                    })
                                {
                                    self.emit_lifecycle_event(
                                        &workspace_id,
                                        crate::workspace_lifecycle::LifecyclePhase::Collecting,
                                        state,
                                        "collected",
                                    );
                                }
                                self.clear_lifecycle_attention(&workspace_id);
                            }
                            Err(error) => {
                                let reason = format!("collection failed: {error}");
                                if let Some(state) =
                                    crate::workspace_lifecycle::update(&workspace_id, |state, _| {
                                        state.preserve(now, reason.clone())
                                    })
                                {
                                    self.emit_lifecycle_event(
                                        &workspace_id,
                                        crate::workspace_lifecycle::LifecyclePhase::Collecting,
                                        state,
                                        "collection_failed",
                                    );
                                }
                                self.raise_lifecycle_attention(
                                    &workspace_id,
                                    now,
                                    "Workspace collection failed",
                                    &reason,
                                );
                            }
                        }
                    }
                }
                changed = true;
            }
        }
        changed
    }
    pub(crate) fn renew_workspace_lifecycle(&mut self, workspace_id: &str, now: u64, reason: &str) {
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
