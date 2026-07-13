use crate::api::schema::{
    AgentTarget, Method, PaneTarget, WorkspaceCandidatesParams, WorkspaceCreateParams,
    WorkspaceExtendParams, WorkspaceTarget,
};
use crate::app::control_plane::{ControlPlaneRequest, ControlPlaneScope, ControlPlaneTarget};
use crate::app::{App, Mode};
use crate::control_plane::{HostRequest, SessionRef};
use crate::control_plane_read::RuntimeAction;

impl App {
    pub(crate) fn open_control_plane(&mut self, scope: ControlPlaneScope) {
        if scope == ControlPlaneScope::Finder && self.state.control_plane.current_session.is_none()
        {
            self.state.control_plane.current_session = Some(SessionRef {
                connection: "local".into(),
                session: crate::session::active_name()
                    .unwrap_or_else(|| crate::session::DEFAULT_SESSION_NAME.into()),
            });
        }
        let target = self.state.control_plane.current_session.clone();
        self.state.control_plane.open(scope);
        self.state.mode = Mode::ControlPlane;
        if scope == ControlPlaneScope::Finder {
            self.seed_local_finder();
            self.state.control_plane.request = None;
            return;
        }
        self.run_control_plane_request();
        if let Some(target) = target {
            if let Err(error) =
                self.activate_control_plane_target(&target.connection, Some(&target.session))
            {
                self.state.control_plane.error = Some(error);
            }
        }
    }

    fn seed_local_finder(&mut self) {
        let Some(target) = self.state.control_plane.current_session.clone() else {
            return;
        };
        if target.connection != "local" {
            return;
        }
        let workspaces = self.workspace_list_info();
        let agents = self.collect_agent_infos();
        if let Some(client) = self.control_plane_client.as_mut() {
            client.seed_runtime(&target, workspaces, agents);
            self.state.control_plane.catalog = client.catalog().clone();
            self.state.control_plane.clamp();
        }
    }

    pub(crate) fn close_control_plane(&mut self) {
        self.control_plane_subscription = None;
        if let Some(client) = self.control_plane_client.as_mut() {
            client.disconnect();
        }
        self.state.mode = Mode::Terminal;
    }

    pub(crate) fn activate_control_plane_target(
        &mut self,
        connection: &str,
        session: Option<&str>,
    ) -> Result<(), String> {
        let client = self
            .control_plane_client
            .as_mut()
            .ok_or_else(|| "control plane is unavailable".to_string())?;
        let target = client.activate(connection, session)?;
        self.control_plane_subscription = Some(client.start_subscription(&target)?);
        self.state.control_plane.candidates = client
            .workspace_candidates(
                &target.connection,
                &target.session,
                WorkspaceCandidatesParams {
                    roots: vec![".".into()],
                    max_depth: Some(2),
                    limit: Some(100),
                    zoxide: true,
                },
            )
            .unwrap_or_default();
        self.state.control_plane.current_connection = Some(target.connection.clone());
        self.state.control_plane.current_session = Some(target);
        Ok(())
    }

    pub(crate) fn poll_control_plane_subscription(&mut self) -> bool {
        let (Some(client), Some(subscription)) = (
            self.control_plane_client.as_mut(),
            self.control_plane_subscription.as_ref(),
        ) else {
            return false;
        };
        match client.drain_subscription(subscription, 64) {
            Ok(count) => {
                let rebuild = client.take_subscription_rebuild_requested();
                if rebuild {
                    if let Some(target) = self.state.control_plane.current_session.clone() {
                        client.refresh_active_runtime(&target);
                        self.control_plane_subscription = client.start_subscription(&target).ok();
                    }
                }
                if count == 0 && !rebuild {
                    return false;
                }
                self.state.control_plane.catalog = client.catalog().clone();
                self.state.control_plane.clamp();
                true
            }
            Err(error) => {
                self.state.control_plane.error = Some(error);
                self.control_plane_subscription = None;
                true
            }
        }
    }

    fn run_local_finder_request(&mut self, request: ControlPlaneRequest) {
        match request {
            ControlPlaneRequest::Refresh => {}
            ControlPlaneRequest::Focus(ControlPlaneTarget::Workspace(workspace)) => {
                self.runtime_workspace_focus("tui.finder.workspace.focus", workspace.workspace_id);
            }
            ControlPlaneRequest::Focus(ControlPlaneTarget::Agent(agent)) => {
                self.dispatch_runtime_mutation(
                    "tui.finder.agent.focus",
                    Method::AgentFocus(AgentTarget {
                        target: agent.pane_id,
                    }),
                );
            }
            ControlPlaneRequest::Focus(ControlPlaneTarget::Candidate { candidate, .. }) => {
                self.runtime_workspace_create(
                    "tui.finder.workspace.create",
                    WorkspaceCreateParams {
                        cwd: Some(candidate.path),
                        focus: true,
                        label: Some(candidate.suggested_name),
                        env: Default::default(),
                    },
                );
            }
            ControlPlaneRequest::CreateWorkspace { root } => {
                self.runtime_workspace_create(
                    "tui.finder.workspace.create",
                    WorkspaceCreateParams {
                        cwd: Some(root),
                        focus: true,
                        label: None,
                        env: Default::default(),
                    },
                );
            }
            ControlPlaneRequest::Stop(ControlPlaneTarget::Workspace(workspace)) => {
                self.dispatch_runtime_mutation(
                    "tui.finder.workspace.stop",
                    Method::WorkspaceStop(WorkspaceTarget {
                        workspace_id: workspace.workspace_id,
                    }),
                );
            }
            ControlPlaneRequest::Stop(ControlPlaneTarget::Agent(agent)) => {
                self.dispatch_runtime_mutation(
                    "tui.finder.agent.stop",
                    Method::PaneClose(PaneTarget {
                        pane_id: agent.pane_id,
                    }),
                );
            }
            ControlPlaneRequest::DeleteWorkspace(workspace) => {
                self.runtime_workspace_close("tui.finder.workspace.close", workspace.workspace_id);
            }
            ControlPlaneRequest::Pin(workspace, pinned) => {
                self.dispatch_runtime_mutation(
                    "tui.finder.workspace.pin",
                    if pinned {
                        Method::WorkspacePin(WorkspaceTarget {
                            workspace_id: workspace.workspace_id,
                        })
                    } else {
                        Method::WorkspaceUnpin(WorkspaceTarget {
                            workspace_id: workspace.workspace_id,
                        })
                    },
                );
            }
            ControlPlaneRequest::Extend(workspace) => {
                self.dispatch_runtime_mutation(
                    "tui.finder.workspace.extend",
                    Method::WorkspaceExtend(WorkspaceExtendParams {
                        workspace_id: workspace.workspace_id,
                        seconds: 3600,
                    }),
                );
            }
            ControlPlaneRequest::Collect(workspace) => {
                self.dispatch_runtime_mutation(
                    "tui.finder.workspace.collect",
                    Method::WorkspaceCollect(WorkspaceTarget {
                        workspace_id: workspace.workspace_id,
                    }),
                );
            }
            _ => {
                self.state.control_plane.error = Some("action is unavailable in Find".into());
            }
        }
    }

    pub(crate) fn run_control_plane_request(&mut self) {
        let Some(request) = self.state.control_plane.request.take() else {
            return;
        };
        if self.state.control_plane.scope == ControlPlaneScope::Finder {
            self.run_local_finder_request(request);
            self.seed_local_finder();
            return;
        }
        let result = match request {
            ControlPlaneRequest::Focus(ControlPlaneTarget::Connection(connection)) => self
                .control_plane_client
                .as_ref()
                .ok_or_else(|| "control plane is unavailable".to_string())
                .and_then(|client| client.reconnect_target(&connection, None))
                .map(|target| self.pending_client_reconnect = Some(target)),
            ControlPlaneRequest::Focus(ControlPlaneTarget::Session(session)) => {
                self.pending_client_reconnect = Some(session);
                Ok(())
            }
            ControlPlaneRequest::Retry => {
                if let Some(target) = self.state.control_plane.reconnect_retry_target.clone() {
                    self.pending_client_reconnect = Some(target);
                    Ok(())
                } else {
                    let client = self
                        .control_plane_client
                        .as_mut()
                        .ok_or_else(|| "control plane is unavailable".to_string());
                    client
                        .and_then(|client| client.retry_attachment())
                        .and_then(|target| {
                            self.control_plane_subscription = Some(
                                self.control_plane_client
                                    .as_ref()
                                    .ok_or_else(|| "control plane is unavailable".to_string())?
                                    .start_subscription(&target)?,
                            );
                            self.state.control_plane.current_connection =
                                Some(target.connection.clone());
                            self.state.control_plane.current_session = Some(target);
                            Ok(())
                        })
                }
            }
            other => {
                let Some(client) = self.control_plane_client.as_mut() else {
                    self.state.control_plane.error = Some("control plane is unavailable".into());
                    return;
                };
                match other {
                    ControlPlaneRequest::Refresh => {
                        client.refresh();
                        Ok(())
                    }
                    ControlPlaneRequest::Focus(ControlPlaneTarget::Workspace(workspace)) => client
                        .execute_workspace_action(&workspace, RuntimeAction::Focus)
                        .map(|_| ()),
                    ControlPlaneRequest::Focus(ControlPlaneTarget::Candidate {
                        session,
                        candidate,
                    }) => client
                        .create_focused_candidate(&session.connection, &session.session, &candidate)
                        .map(|_| ()),
                    ControlPlaneRequest::Focus(ControlPlaneTarget::Agent(agent)) => client
                        .execute_agent_action(&agent, RuntimeAction::Focus)
                        .map(|_| ()),
                    ControlPlaneRequest::CreateWorkspace { root } => (|| {
                        let target = self
                            .state
                            .control_plane
                            .current_session
                            .clone()
                            .ok_or_else(|| {
                                "select a session before creating a workspace".to_string()
                            })?;
                        let candidates = client.workspace_candidates(
                            &target.connection,
                            &target.session,
                            WorkspaceCandidatesParams {
                                roots: vec![root.clone()],
                                max_depth: Some(0),
                                limit: Some(1),
                                zoxide: false,
                            },
                        )?;
                        let candidate = candidates
                            .iter()
                            .find(|candidate| candidate.path == root)
                            .or_else(|| candidates.first())
                            .ok_or_else(|| "no workspace candidate found".to_string())?;
                        client
                            .create_focused_candidate(
                                &target.connection,
                                &target.session,
                                candidate,
                            )
                            .map(|_| ())
                    })(),
                    ControlPlaneRequest::CreateSession {
                        connection,
                        session,
                    } => {
                        let target = SessionRef {
                            connection,
                            session: session.clone(),
                        };
                        client
                            .execute_session_action(&target, HostRequest::SessionCreate { session })
                            .map(|_| ())
                    }
                    ControlPlaneRequest::Stop(ControlPlaneTarget::Session(session)) => client
                        .execute_session_action(
                            &session,
                            HostRequest::SessionStop {
                                session: session.session.clone(),
                            },
                        )
                        .map(|_| ()),
                    ControlPlaneRequest::Stop(ControlPlaneTarget::Workspace(workspace)) => client
                        .execute_workspace_method(
                            &workspace,
                            Method::WorkspaceStop(WorkspaceTarget {
                                workspace_id: workspace.workspace_id.clone(),
                            }),
                        )
                        .map(|_| ()),
                    ControlPlaneRequest::Stop(ControlPlaneTarget::Agent(agent)) => client
                        .execute_agent_action(&agent, RuntimeAction::Stop)
                        .map(|_| ()),
                    ControlPlaneRequest::DeleteSession(session) => client
                        .execute_session_action(
                            &session,
                            HostRequest::SessionDelete {
                                session: session.session.clone(),
                            },
                        )
                        .map(|_| ()),
                    ControlPlaneRequest::DeleteWorkspace(workspace) => client
                        .execute_workspace_method(
                            &workspace,
                            Method::WorkspaceClose(WorkspaceTarget {
                                workspace_id: workspace.workspace_id.clone(),
                            }),
                        )
                        .map(|_| ()),
                    ControlPlaneRequest::Pin(workspace, pinned) => client
                        .execute_workspace_method(
                            &workspace,
                            if pinned {
                                Method::WorkspacePin(WorkspaceTarget {
                                    workspace_id: workspace.workspace_id.clone(),
                                })
                            } else {
                                Method::WorkspaceUnpin(WorkspaceTarget {
                                    workspace_id: workspace.workspace_id.clone(),
                                })
                            },
                        )
                        .map(|_| ()),
                    ControlPlaneRequest::Extend(workspace) => client
                        .execute_workspace_method(
                            &workspace,
                            Method::WorkspaceExtend(WorkspaceExtendParams {
                                workspace_id: workspace.workspace_id.clone(),
                                seconds: 3600,
                            }),
                        )
                        .map(|_| ()),
                    ControlPlaneRequest::Collect(workspace) => client
                        .execute_workspace_method(
                            &workspace,
                            Method::WorkspaceCollect(WorkspaceTarget {
                                workspace_id: workspace.workspace_id.clone(),
                            }),
                        )
                        .map(|_| ()),
                    ControlPlaneRequest::Stop(
                        ControlPlaneTarget::Connection(_) | ControlPlaneTarget::Candidate { .. },
                    ) => Err("target cannot be stopped".into()),
                    ControlPlaneRequest::Focus(ControlPlaneTarget::Connection(_))
                    | ControlPlaneRequest::Focus(ControlPlaneTarget::Session(_))
                    | ControlPlaneRequest::Retry => unreachable!("handled above"),
                }
            }
        };
        if let Err(error) = result {
            self.state.control_plane.error = Some(error);
        } else {
            self.state.control_plane.error = None;
            if let Some(client) = self.control_plane_client.as_mut() {
                client.refresh();
            }
        }
        if let Some(client) = self.control_plane_client.as_ref() {
            self.state.control_plane.catalog = client.catalog().clone();
            self.state.control_plane.clamp();
        }
    }
}
