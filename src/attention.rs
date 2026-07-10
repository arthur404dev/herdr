use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

pub(crate) const MAX_ATTENTION_ITEMS: usize = 256;

#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum AttentionSeverity {
    Info,
    #[default]
    Warning,
    Critical,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct AttentionItem {
    pub source: String,
    pub key: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    pub severity: AttentionSeverity,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tab_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pane_id: Option<String>,
    pub created_at_unix_ms: u64,
    pub updated_at_unix_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AttentionInput {
    pub source: String,
    pub key: String,
    pub title: String,
    pub body: Option<String>,
    pub severity: AttentionSeverity,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct AttentionTarget {
    pub workspace_id: Option<String>,
    pub tab_id: Option<String>,
    pub pane_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AttentionError {
    pub code: &'static str,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AttentionRaiseResult {
    pub item: AttentionItem,
    pub created: bool,
}

#[derive(Debug, Default)]
pub(crate) struct AttentionRegistry {
    items: BTreeMap<(String, String), AttentionItem>,
}

impl AttentionRegistry {
    pub(crate) fn raise(
        &mut self,
        input: AttentionInput,
        target: AttentionTarget,
        now_unix_ms: u64,
    ) -> Result<AttentionRaiseResult, AttentionError> {
        let source = normalize_identity(input.source, "invalid_attention_source", "source")?;
        let key = normalize_identity(input.key, "invalid_attention_key", "key")?;
        let title = normalize_title(input.title)?;
        let body = input.body.map(normalize_body).transpose()?;
        let identity = (source.clone(), key.clone());
        let previous = self.items.get(&identity);
        if previous.is_none() && self.items.len() >= MAX_ATTENTION_ITEMS {
            return Err(AttentionError {
                code: "attention_capacity_reached",
                message: format!("attention registry is limited to {MAX_ATTENTION_ITEMS} items"),
            });
        }

        let created = previous.is_none();
        let created_at_unix_ms = previous
            .map(|item| item.created_at_unix_ms)
            .unwrap_or(now_unix_ms);
        let updated_at_unix_ms = previous
            .map(|item| item.updated_at_unix_ms.saturating_add(1).max(now_unix_ms))
            .unwrap_or(now_unix_ms);
        let item = AttentionItem {
            source,
            key,
            title,
            body,
            severity: input.severity,
            workspace_id: target.workspace_id,
            tab_id: target.tab_id,
            pane_id: target.pane_id,
            created_at_unix_ms,
            updated_at_unix_ms,
        };
        self.items.insert(identity, item.clone());
        Ok(AttentionRaiseResult { item, created })
    }

    pub(crate) fn clear(
        &mut self,
        source: &str,
        key: &str,
    ) -> Result<Option<AttentionItem>, AttentionError> {
        let source = normalize_identity(source.to_string(), "invalid_attention_source", "source")?;
        let key = normalize_identity(key.to_string(), "invalid_attention_key", "key")?;
        Ok(self.items.remove(&(source, key)))
    }

    pub(crate) fn list(&self) -> Vec<AttentionItem> {
        let mut items = self.items.values().cloned().collect::<Vec<_>>();
        items.sort_by(|left, right| {
            severity_rank(right.severity)
                .cmp(&severity_rank(left.severity))
                .then_with(|| right.updated_at_unix_ms.cmp(&left.updated_at_unix_ms))
                .then_with(|| left.source.cmp(&right.source))
                .then_with(|| left.key.cmp(&right.key))
        });
        items
    }
}

fn severity_rank(severity: AttentionSeverity) -> u8 {
    match severity {
        AttentionSeverity::Info => 0,
        AttentionSeverity::Warning => 1,
        AttentionSeverity::Critical => 2,
    }
}

fn normalize_identity(
    value: String,
    code: &'static str,
    field: &str,
) -> Result<String, AttentionError> {
    let has_control = value.chars().any(char::is_control);
    let value = value.trim().to_string();
    if has_control || !(1..=64).contains(&value.chars().count()) {
        return Err(AttentionError {
            code,
            message: format!("attention {field} must be 1..64 printable characters"),
        });
    }
    Ok(value)
}

fn normalize_title(value: String) -> Result<String, AttentionError> {
    if value
        .chars()
        .any(|ch| ch.is_control() && !matches!(ch, '\n' | '\r' | '\t'))
    {
        return Err(AttentionError {
            code: "invalid_attention_title",
            message: "attention title contains unsupported control characters".into(),
        });
    }
    let value = value.split_whitespace().collect::<Vec<_>>().join(" ");
    if !(1..=160).contains(&value.chars().count()) {
        return Err(AttentionError {
            code: "invalid_attention_title",
            message: "attention title must be 1..160 characters after normalization".into(),
        });
    }
    Ok(value)
}

fn normalize_body(value: String) -> Result<String, AttentionError> {
    if value
        .chars()
        .any(|ch| ch.is_control() && !matches!(ch, '\n' | '\r' | '\t'))
    {
        return Err(AttentionError {
            code: "invalid_attention_body",
            message: "attention body contains unsupported control characters".into(),
        });
    }
    let value = value
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .replace('\t', " ");
    let value = value.trim().to_string();
    if value.chars().count() > 1000 {
        return Err(AttentionError {
            code: "invalid_attention_body",
            message: "attention body must be at most 1000 characters after normalization".into(),
        });
    }
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input(source: &str, key: &str, severity: AttentionSeverity) -> AttentionInput {
        AttentionInput {
            source: source.into(),
            key: key.into(),
            title: "  build\nfailed  ".into(),
            body: Some(" details\r\nnext\tstep ".into()),
            severity,
        }
    }

    #[test]
    fn raise_normalizes_text_and_upserts_one_identity() {
        let mut registry = AttentionRegistry::default();
        let created = registry
            .raise(
                input(" ci ", " build ", AttentionSeverity::Warning),
                AttentionTarget::default(),
                100,
            )
            .unwrap();
        let updated = registry
            .raise(
                AttentionInput {
                    title: "fixed".into(),
                    body: None,
                    severity: AttentionSeverity::Info,
                    ..input("ci", "build", AttentionSeverity::Warning)
                },
                AttentionTarget::default(),
                100,
            )
            .unwrap();

        assert!(created.created);
        assert_eq!(created.item.source, "ci");
        assert_eq!(created.item.key, "build");
        assert_eq!(created.item.title, "build failed");
        assert_eq!(created.item.body.as_deref(), Some("details\nnext step"));
        assert!(!updated.created);
        assert_eq!(updated.item.created_at_unix_ms, 100);
        assert_eq!(updated.item.updated_at_unix_ms, 101);
        assert_eq!(registry.list(), vec![updated.item]);
    }

    #[test]
    fn validation_uses_stable_field_codes_and_rejects_terminal_controls() {
        let cases = [
            ("", "key", "title", None, "invalid_attention_source"),
            (
                &"s".repeat(65),
                "key",
                "title",
                None,
                "invalid_attention_source",
            ),
            ("\nsource", "key", "title", None, "invalid_attention_source"),
            (
                "source",
                "\u{1b}key",
                "title",
                None,
                "invalid_attention_key",
            ),
            ("source", "key", " \n\t ", None, "invalid_attention_title"),
            (
                "source",
                "key",
                &"t".repeat(161),
                None,
                "invalid_attention_title",
            ),
            (
                "source",
                "key",
                "\u{1b}[31mred",
                None,
                "invalid_attention_title",
            ),
            (
                "source",
                "key",
                "title",
                Some("bad\0body"),
                "invalid_attention_body",
            ),
            (
                "source",
                "key",
                "title",
                Some(&"b".repeat(1001)),
                "invalid_attention_body",
            ),
        ];

        for (source, key, title, body, code) in cases {
            let error = AttentionRegistry::default()
                .raise(
                    AttentionInput {
                        source: source.into(),
                        key: key.into(),
                        title: title.into(),
                        body: body.map(str::to_string),
                        severity: AttentionSeverity::Warning,
                    },
                    AttentionTarget::default(),
                    1,
                )
                .unwrap_err();
            assert_eq!(error.code, code);
        }
    }

    #[test]
    fn capacity_rejects_new_identity_but_allows_updates() {
        let mut registry = AttentionRegistry::default();
        for index in 0..MAX_ATTENTION_ITEMS {
            registry
                .raise(
                    input("source", &format!("key-{index}"), AttentionSeverity::Info),
                    AttentionTarget::default(),
                    index as u64,
                )
                .unwrap();
        }

        let error = registry
            .raise(
                input("source", "overflow", AttentionSeverity::Info),
                AttentionTarget::default(),
                999,
            )
            .unwrap_err();
        assert_eq!(error.code, "attention_capacity_reached");
        assert!(
            !registry
                .raise(
                    input("source", "key-0", AttentionSeverity::Critical),
                    AttentionTarget::default(),
                    999,
                )
                .unwrap()
                .created
        );
        assert_eq!(registry.list().len(), MAX_ATTENTION_ITEMS);
    }

    #[test]
    fn list_is_deterministic_by_severity_update_source_key() {
        let mut registry = AttentionRegistry::default();
        for (source, key, severity, now) in [
            ("z", "b", AttentionSeverity::Warning, 10),
            ("a", "a", AttentionSeverity::Critical, 5),
            ("z", "a", AttentionSeverity::Warning, 10),
            ("a", "i", AttentionSeverity::Info, 20),
        ] {
            registry
                .raise(
                    input(source, key, severity),
                    AttentionTarget::default(),
                    now,
                )
                .unwrap();
        }

        assert_eq!(
            registry
                .list()
                .into_iter()
                .map(|item| (item.source, item.key))
                .collect::<Vec<_>>(),
            vec![
                ("a".into(), "a".into()),
                ("z".into(), "a".into()),
                ("z".into(), "b".into()),
                ("a".into(), "i".into()),
            ]
        );
    }

    #[test]
    fn clear_is_idempotent_and_validates_identity() {
        let mut registry = AttentionRegistry::default();
        assert_eq!(registry.clear("source", "missing").unwrap(), None);
        registry
            .raise(
                input("source", "key", AttentionSeverity::Warning),
                AttentionTarget::default(),
                1,
            )
            .unwrap();
        assert_eq!(registry.clear("source", "key").unwrap().unwrap().key, "key");
        assert_eq!(registry.clear("source", "key").unwrap(), None);
        assert_eq!(
            registry.clear("\0", "key").unwrap_err().code,
            "invalid_attention_source"
        );
    }
}
