use crate::api::schema::{AttentionClearParams, AttentionRaiseParams, ResponseResult};
use crate::app::App;
use crate::attention::{AttentionInput, AttentionTarget};

impl App {
    pub(super) fn handle_attention_raise(
        &mut self,
        id: String,
        params: AttentionRaiseParams,
    ) -> String {
        let result = match self.link_attention_raise(params) {
            Ok(result) => result,
            Err((code, message)) => return super::responses::encode_error(id, code, message),
        };
        super::responses::encode_success(
            id,
            ResponseResult::AttentionRaised {
                item: result.item,
                created: result.created,
            },
        )
    }

    pub(crate) fn link_attention_raise(
        &mut self,
        params: AttentionRaiseParams,
    ) -> Result<crate::attention::AttentionRaiseResult, (&'static str, String)> {
        let target = self.resolve_attention_target(
            params.workspace_id.as_deref(),
            params.tab_id.as_deref(),
            params.pane_id.as_deref(),
        )?;
        let result = self
            .state
            .attention
            .raise(
                AttentionInput {
                    source: params.source,
                    key: params.key,
                    title: params.title,
                    body: params.body,
                    severity: params.severity,
                },
                target,
                current_unix_ms(),
            )
            .map_err(|error| (error.code, error.message))?;
        let event = if result.created {
            crate::api::schema::EventEnvelope {
                event: crate::api::schema::EventKind::AttentionRaised,
                data: crate::api::schema::EventData::AttentionRaised {
                    item: result.item.clone(),
                },
            }
        } else {
            crate::api::schema::EventEnvelope {
                event: crate::api::schema::EventKind::AttentionUpdated,
                data: crate::api::schema::EventData::AttentionUpdated {
                    item: result.item.clone(),
                },
            }
        };
        self.emit_event(event);
        Ok(result)
    }

    pub(super) fn handle_attention_clear(
        &mut self,
        id: String,
        params: AttentionClearParams,
    ) -> String {
        let item = match self.link_attention_clear(&params.source, &params.key) {
            Ok(item) => item,
            Err((code, message)) => return super::responses::encode_error(id, code, message),
        };
        super::responses::encode_success(
            id,
            ResponseResult::AttentionCleared {
                cleared: item.is_some(),
                item,
            },
        )
    }

    pub(crate) fn link_attention_clear(
        &mut self,
        source: &str,
        key: &str,
    ) -> Result<Option<crate::api::schema::AttentionItem>, (&'static str, String)> {
        let item = self
            .state
            .attention
            .clear(source, key)
            .map_err(|error| (error.code, error.message))?;
        if let Some(item) = item.as_ref() {
            self.emit_event(crate::api::schema::EventEnvelope {
                event: crate::api::schema::EventKind::AttentionCleared,
                data: crate::api::schema::EventData::AttentionCleared { item: item.clone() },
            });
        }
        Ok(item)
    }

    pub(super) fn handle_attention_list(&self, id: String) -> String {
        super::responses::encode_success(
            id,
            ResponseResult::AttentionList {
                items: self.link_attention_list(),
            },
        )
    }

    pub(crate) fn link_attention_list(&self) -> Vec<crate::api::schema::AttentionItem> {
        self.state.attention.list()
    }

    fn resolve_attention_target(
        &self,
        workspace_id: Option<&str>,
        tab_id: Option<&str>,
        pane_id: Option<&str>,
    ) -> Result<AttentionTarget, (&'static str, String)> {
        if let Some(pane_id) = pane_id {
            let (pane_ws_idx, pane_id) = self.parse_pane_id(pane_id).ok_or_else(|| {
                (
                    "pane_not_found",
                    "attention pane target was not found".into(),
                )
            })?;
            let workspace = self.state.workspaces.get(pane_ws_idx).ok_or_else(|| {
                (
                    "pane_not_found",
                    "attention pane target was not found".into(),
                )
            })?;
            let pane_tab_idx = workspace.find_tab_index_for_pane(pane_id).ok_or_else(|| {
                (
                    "pane_not_found",
                    "attention pane target was not found".into(),
                )
            })?;
            self.validate_attention_parent_targets(
                workspace_id,
                tab_id,
                pane_ws_idx,
                Some(pane_tab_idx),
            )?;
            let canonical_tab_id =
                self.public_tab_id(pane_ws_idx, pane_tab_idx)
                    .ok_or_else(|| {
                        (
                            "invalid_attention_target",
                            "attention pane target has no public tab id".into(),
                        )
                    })?;
            let canonical_pane_id = self.public_pane_id(pane_ws_idx, pane_id).ok_or_else(|| {
                (
                    "invalid_attention_target",
                    "attention pane target has no public pane id".into(),
                )
            })?;
            return Ok(AttentionTarget {
                workspace_id: Some(self.public_workspace_id(pane_ws_idx)),
                tab_id: Some(canonical_tab_id),
                pane_id: Some(canonical_pane_id),
            });
        }

        if let Some(tab_id) = tab_id {
            let (tab_ws_idx, tab_idx) = self
                .parse_tab_id(tab_id)
                .ok_or_else(|| ("tab_not_found", "attention tab target was not found".into()))?;
            self.validate_attention_parent_targets(workspace_id, None, tab_ws_idx, None)?;
            let canonical_tab_id = self.public_tab_id(tab_ws_idx, tab_idx).ok_or_else(|| {
                (
                    "invalid_attention_target",
                    "attention tab target has no public id".into(),
                )
            })?;
            return Ok(AttentionTarget {
                workspace_id: Some(self.public_workspace_id(tab_ws_idx)),
                tab_id: Some(canonical_tab_id),
                pane_id: None,
            });
        }

        if let Some(workspace_id) = workspace_id {
            let ws_idx = self.attention_workspace_index(workspace_id)?;
            return Ok(AttentionTarget {
                workspace_id: Some(self.public_workspace_id(ws_idx)),
                tab_id: None,
                pane_id: None,
            });
        }

        Ok(AttentionTarget::default())
    }

    fn validate_attention_parent_targets(
        &self,
        workspace_id: Option<&str>,
        tab_id: Option<&str>,
        expected_ws_idx: usize,
        expected_tab_idx: Option<usize>,
    ) -> Result<(), (&'static str, String)> {
        if let Some(workspace_id) = workspace_id {
            if self.attention_workspace_index(workspace_id)? != expected_ws_idx {
                return Err((
                    "invalid_attention_target",
                    "attention target ids refer to different workspaces".into(),
                ));
            }
        }
        if let Some(tab_id) = tab_id {
            let (ws_idx, tab_idx) = self
                .parse_tab_id(tab_id)
                .ok_or_else(|| ("tab_not_found", "attention tab target was not found".into()))?;
            if ws_idx != expected_ws_idx || expected_tab_idx.is_some_and(|idx| idx != tab_idx) {
                return Err((
                    "invalid_attention_target",
                    "attention target ids refer to different tabs or workspaces".into(),
                ));
            }
        }
        Ok(())
    }

    fn attention_workspace_index(
        &self,
        workspace_id: &str,
    ) -> Result<usize, (&'static str, String)> {
        let ws_idx = self.parse_workspace_id(workspace_id).ok_or_else(|| {
            (
                "workspace_not_found",
                "attention workspace target was not found".into(),
            )
        })?;
        self.state.workspaces.get(ws_idx).ok_or_else(|| {
            (
                "workspace_not_found",
                "attention workspace target was not found".into(),
            )
        })?;
        Ok(ws_idx)
    }
}

fn current_unix_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis().min(u128::from(u64::MAX)) as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::schema::{
        AttentionClearParams, AttentionRaiseParams, AttentionSeverity, EmptyParams, EventData,
        EventKind, Method, Request,
    };

    fn app_with_adversarial_ids() -> (App, crate::api::EventHub) {
        let event_hub = crate::api::EventHub::default();
        let (_api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(
            &crate::config::Config::default(),
            true,
            None,
            api_rx,
            event_hub.clone(),
        );
        app.state = crate::app::state::AppState::test_with_adversarial_identity_state();
        (app, event_hub)
    }

    fn raise(source: &str, key: &str) -> AttentionRaiseParams {
        AttentionRaiseParams {
            source: source.into(),
            key: key.into(),
            title: "Needs review".into(),
            body: Some("Please inspect the build".into()),
            severity: AttentionSeverity::Warning,
            workspace_id: None,
            tab_id: None,
            pane_id: None,
        }
    }

    fn request(app: &mut App, method: Method) -> serde_json::Value {
        serde_json::from_str(&app.handle_api_request(Request {
            id: "attention-test".into(),
            method,
        }))
        .unwrap()
    }

    #[test]
    fn raise_derives_canonical_target_from_adversarial_pane_id() {
        let (mut app, _) = app_with_adversarial_ids();
        let ws = &app.state.workspaces[0];
        let (&pane_id, _) = ws
            .public_pane_numbers
            .iter()
            .find(|(pane_id, number)| pane_id.raw() as usize != **number)
            .unwrap();
        let pane_public_id = app.public_pane_id(0, pane_id).unwrap();
        let tab_idx = ws.find_tab_index_for_pane(pane_id).unwrap();
        let tab_public_id = app.public_tab_id(0, tab_idx).unwrap();
        let workspace_id = ws.id.clone();
        let mut params = raise("plugin", "review");
        params.pane_id = Some(pane_public_id.clone());

        let response = request(&mut app, Method::AttentionRaise(params));

        assert_eq!(response["result"]["type"], "attention_raised");
        assert_eq!(response["result"]["created"], true);
        assert_eq!(response["result"]["item"]["pane_id"], pane_public_id);
        assert_eq!(response["result"]["item"]["tab_id"], tab_public_id);
        assert_eq!(response["result"]["item"]["workspace_id"], workspace_id);
        app.state.assert_invariants_for_test();
    }

    #[test]
    fn target_errors_are_stable_and_relationships_are_not_trusted() {
        let (mut app, event_hub) = app_with_adversarial_ids();
        for (params, code) in [
            (
                {
                    let mut params = raise("source", "workspace");
                    params.workspace_id = Some("missing".into());
                    params
                },
                "workspace_not_found",
            ),
            (
                {
                    let mut params = raise("source", "tab");
                    params.tab_id = Some("missing".into());
                    params
                },
                "tab_not_found",
            ),
            (
                {
                    let mut params = raise("source", "pane");
                    params.pane_id = Some("missing".into());
                    params
                },
                "pane_not_found",
            ),
        ] {
            assert_eq!(
                request(&mut app, Method::AttentionRaise(params))["error"]["code"],
                code
            );
        }

        let workspace_id = app.state.workspaces[0].id.clone();
        let first_tab_id = app.public_tab_id(0, 0).unwrap();
        let second_tab_id = app.public_tab_id(0, 1).unwrap();
        let pane = app.state.workspaces[0].tabs[0].root_pane;
        let pane_id = app.public_pane_id(0, pane).unwrap();
        let mut contradictory = raise("source", "contradiction");
        contradictory.workspace_id = Some(workspace_id);
        contradictory.tab_id = Some(second_tab_id);
        contradictory.pane_id = Some(pane_id);
        assert_eq!(
            request(&mut app, Method::AttentionRaise(contradictory))["error"]["code"],
            "invalid_attention_target"
        );

        app.state
            .workspaces
            .push(crate::workspace::Workspace::test_new("other"));
        app.state.ensure_test_terminals();
        let mut wrong_workspace = raise("source", "wrong-workspace");
        wrong_workspace.workspace_id = Some(app.state.workspaces[1].id.clone());
        wrong_workspace.tab_id = Some(first_tab_id);
        assert_eq!(
            request(&mut app, Method::AttentionRaise(wrong_workspace))["error"]["code"],
            "invalid_attention_target"
        );
        assert!(app.state.attention.list().is_empty());
        assert_eq!(event_hub.current_sequence(), 0);
        app.state.assert_invariants_for_test();
    }

    #[test]
    fn field_validation_and_capacity_errors_reach_the_api_unchanged() {
        let (mut app, event_hub) = app_with_adversarial_ids();
        for (params, code) in [
            (
                {
                    let mut params = raise("", "key");
                    params.body = None;
                    params
                },
                "invalid_attention_source",
            ),
            (raise("source", "\0"), "invalid_attention_key"),
            (
                {
                    let mut params = raise("source", "title");
                    params.title = "\u{1b}[31mred".into();
                    params
                },
                "invalid_attention_title",
            ),
            (
                {
                    let mut params = raise("source", "body");
                    params.body = Some("bad\0body".into());
                    params
                },
                "invalid_attention_body",
            ),
        ] {
            assert_eq!(
                request(&mut app, Method::AttentionRaise(params))["error"]["code"],
                code
            );
        }

        assert!(app.state.attention.list().is_empty());
        assert_eq!(event_hub.current_sequence(), 0);
        for index in 0..crate::attention::MAX_ATTENTION_ITEMS {
            let response = request(
                &mut app,
                Method::AttentionRaise(raise("capacity", &format!("key-{index}"))),
            );
            assert_eq!(response["result"]["created"], true);
        }
        let before_overflow = event_hub.current_sequence();
        assert_eq!(
            request(
                &mut app,
                Method::AttentionRaise(raise("capacity", "overflow"))
            )["error"]["code"],
            "attention_capacity_reached"
        );
        assert_eq!(event_hub.current_sequence(), before_overflow);
        assert_eq!(
            request(&mut app, Method::AttentionRaise(raise("capacity", "key-0")))["result"]
                ["created"],
            false
        );
        assert_eq!(event_hub.current_sequence(), before_overflow + 1);
    }

    #[test]
    fn raise_update_clear_emit_exact_events_and_absent_clear_is_silent() {
        let (mut app, event_hub) = app_with_adversarial_ids();
        let raised = request(&mut app, Method::AttentionRaise(raise("plugin", "review")));
        let mut update = raise("plugin", "review");
        update.severity = AttentionSeverity::Critical;
        let updated = request(&mut app, Method::AttentionRaise(update));
        let cleared = request(
            &mut app,
            Method::AttentionClear(AttentionClearParams {
                source: "plugin".into(),
                key: "review".into(),
            }),
        );
        let absent = request(
            &mut app,
            Method::AttentionClear(AttentionClearParams {
                source: "plugin".into(),
                key: "review".into(),
            }),
        );

        assert_eq!(raised["result"]["created"], true);
        assert_eq!(updated["result"]["created"], false);
        assert_eq!(cleared["result"]["cleared"], true);
        assert_eq!(absent["result"]["cleared"], false);
        assert!(absent["result"].get("item").is_none());
        let events = event_hub.events_after(0);
        assert_eq!(events.len(), 3);
        assert_eq!(events[0].1.event, EventKind::AttentionRaised);
        assert_eq!(events[1].1.event, EventKind::AttentionUpdated);
        assert_eq!(events[2].1.event, EventKind::AttentionCleared);
        let EventData::AttentionCleared { item } = &events[2].1.data else {
            panic!("expected attention cleared payload");
        };
        assert_eq!(item.source, "plugin");
        assert_eq!(item.key, "review");
    }

    #[test]
    fn list_contains_only_explicit_items_in_deterministic_order() {
        let (mut app, _) = app_with_adversarial_ids();
        app.state.terminals.values_mut().next().unwrap().state = crate::detect::AgentState::Blocked;
        let empty = request(&mut app, Method::AttentionList(EmptyParams::default()));
        assert_eq!(empty["result"]["items"], serde_json::json!([]));

        let mut info = raise("plugin", "info");
        info.severity = AttentionSeverity::Info;
        request(&mut app, Method::AttentionRaise(info));
        let mut critical = raise("plugin", "critical");
        critical.severity = AttentionSeverity::Critical;
        request(&mut app, Method::AttentionRaise(critical));

        let listed = request(&mut app, Method::AttentionList(EmptyParams::default()));
        assert_eq!(listed["result"]["items"].as_array().unwrap().len(), 2);
        assert_eq!(listed["result"]["items"][0]["key"], "critical");
        assert_eq!(listed["result"]["items"][1]["key"], "info");
        app.state.assert_invariants_for_test();
    }
}
