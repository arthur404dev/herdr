//! Committed Axis Link v1 schema artifacts and canonical internal runtime.

// The schema is ratified and compiled before production endpoint cutover.
// Generated naming/layout and pbjson 0.7 output must remain byte-stable.
#[allow(
    dead_code,
    clippy::enum_variant_names,
    clippy::large_enum_variant,
    clippy::useless_borrows_in_formatting
)]
pub mod generated {
    include!("generated/axis.link.v1.rs");
    include!("generated/axis.link.v1.serde.rs");

    pub const PROTOCOL_MAJOR: u32 = 1;
}

pub(super) const MAX_LAYOUT_PANES: usize = 24;
pub(super) const MAX_LAYOUT_SPLITS: usize = 23;
pub(super) const MAX_LAYOUT_NODES: usize = 47;
pub(super) const MAX_LAYOUT_DEPTH: usize = 16;

pub(crate) fn new_identity() -> std::io::Result<[u8; 16]> {
    new_identity_with(|bytes| {
        getrandom::fill(bytes)
            .map_err(|error| std::io::Error::other(format!("OS CSPRNG unavailable: {error}")))
    })
}

fn new_identity_with(
    fill: impl FnOnce(&mut [u8]) -> std::io::Result<()>,
) -> std::io::Result<[u8; 16]> {
    let mut identity = [0; 16];
    fill(&mut identity)?;
    if identity == [0; 16] {
        return Err(std::io::Error::other(
            "OS CSPRNG returned an invalid zero identity",
        ));
    }
    Ok(identity)
}

pub mod attachment;
pub mod automation_client;
pub mod carrier;
pub mod client_runtime;
pub mod contract;
pub mod core;
pub mod handoff;
pub mod operation;
pub mod presentation;
pub mod request;
pub mod runtime;
pub(crate) mod session_query;
pub mod staging;
pub mod state;
pub mod stream;
pub mod terminal;
pub mod update_manifest_verifier;

#[cfg(test)]
mod tests {
    use super::generated as current;
    use prost::Message;

    #[test]
    fn identity_generation_propagates_entropy_failure_and_rejects_zero() {
        let unavailable = super::new_identity_with(|_| {
            Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "injected entropy failure",
            ))
        });
        assert_eq!(
            unavailable.unwrap_err().kind(),
            std::io::ErrorKind::NotFound
        );
        assert!(super::new_identity_with(|_| Ok(())).is_err());
    }

    #[test]
    fn identity_generation_uses_all_injected_bytes() {
        let first = super::new_identity_with(|bytes| {
            bytes.copy_from_slice(&[1; 16]);
            Ok(())
        })
        .unwrap();
        let second = super::new_identity_with(|bytes| {
            bytes.copy_from_slice(&[2; 16]);
            Ok(())
        })
        .unwrap();
        assert_eq!(first, [1; 16]);
        assert_eq!(second, [2; 16]);
        assert_ne!(first, second);
    }

    // Generated from proto/fixtures/axis_link_v1_newer.proto, not handwritten.
    #[allow(dead_code, clippy::enum_variant_names)]
    mod newer {
        include!("generated/axis.link.v1.newer.rs");
    }

    #[derive(Clone, PartialEq, Message)]
    struct PriorClipboardOffer {
        #[prost(string, tag = "1")]
        object_id: String,
        #[prost(string, tag = "2")]
        media_type: String,
        #[prost(uint64, tag = "3")]
        declared_size: u64,
        #[prost(bytes = "vec", tag = "4")]
        sha256: Vec<u8>,
    }

    #[derive(Clone, PartialEq, Message)]
    struct PriorClientEffectResult {
        #[prost(uint64, tag = "1")]
        request_id: u64,
        #[prost(oneof = "prior_client_effect_result::Outcome", tags = "2, 3")]
        outcome: Option<prior_client_effect_result::Outcome>,
    }

    mod prior_client_effect_result {
        #[derive(Clone, PartialEq, ::prost::Oneof)]
        pub enum Outcome {
            #[prost(message, tag = "2")]
            Success(super::current::EmptyResult),
            #[prost(message, tag = "3")]
            Error(super::current::Error),
        }
    }

    fn current_ping() -> current::Envelope {
        current::Envelope {
            protocol_major: 1,
            protocol_minor: 0,
            server_instance_id: vec![0x11; 16],
            attachment_id: vec![0x22; 16],
            message_id: 1,
            priority: current::Priority::Control.into(),
            body: Some(current::envelope::Body::Request(current::Request {
                request_id: 7,
                operation: current::OperationCode::OperationPing.into(),
                deadline_ms: 5_000,
                idempotency_key: None,
                arguments: Some(current::OperationArguments {
                    value: Some(current::operation_arguments::Value::Empty(
                        current::EmptyArguments {},
                    )),
                }),
            })),
        }
    }

    #[test]
    fn clipboard_text_fields_are_additive_for_prior_and_current_peers() {
        let current_offer = current::ClipboardOffer {
            object_id: String::new(),
            media_type: "text/plain".into(),
            declared_size: 5,
            sha256: Vec::new(),
            text: Some("hello".into()),
        };
        let prior_offer = PriorClipboardOffer::decode(current_offer.encode_to_vec().as_slice())
            .expect("prior peer ignores additive inline text");
        assert_eq!(prior_offer.media_type, "text/plain");
        assert_eq!(prior_offer.declared_size, 5);

        let old_offer = PriorClipboardOffer {
            object_id: "object".into(),
            media_type: "image/png".into(),
            declared_size: 3,
            sha256: vec![7; 32],
        };
        let decoded = current::ClipboardOffer::decode(old_offer.encode_to_vec().as_slice())
            .expect("current peer decodes prior offer");
        assert_eq!(decoded.text, None);
        assert_eq!(decoded.object_id, "object");

        let current_result = current::ClientEffectResult {
            request_id: 9,
            outcome: Some(current::client_effect_result::Outcome::ClipboardOffer(
                current_offer,
            )),
        };
        let prior_result =
            PriorClientEffectResult::decode(current_result.encode_to_vec().as_slice())
                .expect("prior peer ignores additive result outcome");
        assert_eq!(prior_result.request_id, 9);
        assert_eq!(prior_result.outcome, None);

        let prior_success = PriorClientEffectResult {
            request_id: 10,
            outcome: Some(prior_client_effect_result::Outcome::Success(
                current::EmptyResult {},
            )),
        };
        assert!(matches!(
            current::ClientEffectResult::decode(prior_success.encode_to_vec().as_slice())
                .expect("current peer decodes prior success")
                .outcome,
            Some(current::client_effect_result::Outcome::Success(_))
        ));
    }

    #[test]
    fn schema_roundtrip_and_protojson_are_canonical() {
        let envelope = current_ping();
        let bytes = envelope.encode_to_vec();
        assert_eq!(
            current::Envelope::decode(bytes.as_slice()).unwrap(),
            envelope
        );

        let json = serde_json::to_value(&envelope).unwrap();
        assert_eq!(json["messageId"], "1");
        assert_eq!(json["serverInstanceId"], "EREREREREREREREREREREQ==");
        assert_eq!(json["priority"], "PRIORITY_CONTROL");
        assert_eq!(json["request"]["requestId"], "7");
        assert_eq!(json["request"]["operation"], "OPERATION_PING");
        assert!(
            serde_json::from_value::<current::Request>(serde_json::json!({
                "requestId": "1",
                "operation": "OPERATION_PING",
                "deadlineMs": 5000,
                "unknown": true
            }))
            .is_err()
        );
    }

    #[test]
    fn amended_pane_neighbor_rejects_old_selector_and_requires_direction() {
        use super::operation::{metadata, validate_arguments};

        let operation = current::OperationCode::OperationPaneNeighbor;
        let metadata = metadata(operation).unwrap();
        let old = current::OperationArguments {
            value: Some(current::operation_arguments::Value::Selector(
                current::ResourceSelector {
                    pane_id: Some("pane-7".into()),
                    ..Default::default()
                },
            )),
        };
        assert!(!validate_arguments(metadata, &old));

        let exact = |direction| current::OperationArguments {
            value: Some(current::operation_arguments::Value::PaneNeighbor(
                current::PaneNeighborArguments {
                    target: Some(current::ResourceSelector {
                        pane_id: Some("pane-7".into()),
                        ..Default::default()
                    }),
                    direction,
                },
            )),
        };
        assert!(!validate_arguments(metadata, &exact(0)));
        assert!(validate_arguments(
            metadata,
            &exact(current::Direction::Left.into())
        ));
    }

    #[test]
    fn amended_pane_neighbor_protojson_and_layout_result_are_typed() {
        let fixture: current::Envelope = serde_json::from_str(include_str!(
            "../../docs/next/schema/fixtures/pane-neighbor.json"
        ))
        .unwrap();
        let Some(current::envelope::Body::Request(request)) = fixture.body else {
            panic!("fixture must contain a request");
        };
        let Some(current::operation_arguments::Value::PaneNeighbor(arguments)) =
            request.arguments.and_then(|arguments| arguments.value)
        else {
            panic!("pane neighbor must use its dedicated oneof arm");
        };
        assert_eq!(arguments.direction, current::Direction::Left as i32);
        assert_eq!(arguments.target.unwrap().pane_id.as_deref(), Some("pane-7"));

        let result = current::OperationResult {
            code: current::ResultCode::ResultPaneNeighbor.into(),
            value: Some(current::operation_result::Value::PaneNeighbor(
                current::PaneNeighborResult {
                    pane_id: "pane-7".into(),
                    direction: current::Direction::Left.into(),
                    neighbor_pane_id: Some("pane-6".into()),
                    layout: Some(current::PaneLayoutState {
                        workspace_id: "workspace-1".into(),
                        tab_id: "tab-1".into(),
                        ownership_generation: 9,
                        zoomed: false,
                        focused_pane_id: "pane-7".into(),
                        outer_area: Some(current::PaneRectangle {
                            x: 0,
                            y: 0,
                            width: 160,
                            height: 48,
                        }),
                        root: None,
                        panes: vec![],
                        splits: vec![],
                        content_area: None,
                        zoomed_pane_id: None,
                    }),
                },
            )),
        };
        assert_eq!(
            current::OperationResult::decode(result.encode_to_vec().as_slice()).unwrap(),
            result
        );
    }

    #[test]
    fn manifest_and_config_results_are_reachable_with_typed_payloads() {
        use current::operation_result::Value;

        let results = [
            current::OperationResult {
                code: current::ResultCode::ResultAgentManifestReload.into(),
                value: Some(Value::AgentManifestReload(
                    current::AgentManifestReloadResult { manifests: vec![] },
                )),
            },
            current::OperationResult {
                code: current::ResultCode::ResultAgentManifestStatus.into(),
                value: Some(Value::AgentManifestStatus(
                    current::AgentManifestStatusResult {
                        last_check_unix: Some(7),
                        last_result: Some("checked".into()),
                        manifests: vec![],
                    },
                )),
            },
            current::OperationResult {
                code: current::ResultCode::ResultConfigReload.into(),
                value: Some(Value::ConfigReload(current::ConfigReloadResult {
                    status: current::ConfigReloadStatus::Applied.into(),
                    diagnostics: vec![],
                })),
            },
        ];
        for result in results {
            let encoded = result.encode_to_vec();
            assert_eq!(
                current::OperationResult::decode(encoded.as_slice()).unwrap(),
                result
            );
        }
    }

    #[test]
    fn genuinely_newer_oneof_is_missing_to_current_reader() {
        let future = newer::Envelope {
            protocol_major: 1,
            protocol_minor: 1,
            server_instance_id: vec![1; 16],
            attachment_id: vec![2; 16],
            message_id: 1,
            priority: newer::Priority::Future.into(),
            body: Some(newer::envelope::Body::FutureControl(newer::FutureControl {
                value: "future".into(),
            })),
        };
        let decoded = current::Envelope::decode(future.encode_to_vec().as_slice()).unwrap();
        assert!(
            decoded.body.is_none(),
            "unknown body must not become an operation"
        );
        assert!(current::Priority::try_from(decoded.priority).is_err());
    }

    #[test]
    fn genuinely_newer_operation_retains_safe_request_correlation() {
        let future = newer::Envelope {
            protocol_major: 1,
            protocol_minor: 1,
            server_instance_id: vec![1; 16],
            attachment_id: vec![2; 16],
            message_id: 1,
            priority: newer::Priority::Control.into(),
            body: Some(newer::envelope::Body::Request(newer::Request {
                request_id: 99,
                operation: newer::OperationCode::OperationFuture.into(),
                deadline_ms: 5_000,
                arguments: None,
            })),
        };
        let decoded = current::Envelope::decode(future.encode_to_vec().as_slice()).unwrap();
        let Some(current::envelope::Body::Request(request)) = decoded.body else {
            panic!("known Request body must decode");
        };
        assert_eq!(request.request_id, 99);
        assert!(current::OperationCode::try_from(request.operation).is_err());
    }

    #[test]
    fn descriptor_keeps_all_field_numbers_and_reservations_disjoint() {
        let bytes = include_bytes!("../../proto/generated/axis_link_v1_descriptor.bin");
        let set = prost_types::FileDescriptorSet::decode(bytes.as_slice()).unwrap();
        let file = set
            .file
            .iter()
            .find(|file| file.name.as_deref() == Some("axis_link_v1.proto"))
            .unwrap();
        for message in &file.message_type {
            let numbers: std::collections::BTreeSet<_> = message
                .field
                .iter()
                .map(|field| field.number.unwrap())
                .collect();
            assert_eq!(numbers.len(), message.field.len(), "duplicate field number");
            if !message.field.is_empty() {
                assert!(
                    !message.reserved_range.is_empty(),
                    "message lacks reservations"
                );
            }
            for number in numbers {
                assert!(!message.reserved_range.iter().any(|range| {
                    range.start.unwrap() <= number && number < range.end.unwrap()
                }));
            }
        }
        for enumeration in &file.enum_type {
            let numbers: std::collections::BTreeSet<_> = enumeration
                .value
                .iter()
                .map(|value| value.number.unwrap())
                .collect();
            assert_eq!(
                numbers.len(),
                enumeration.value.len(),
                "duplicate enum value"
            );
            for number in numbers {
                assert!(!enumeration.reserved_range.iter().any(|range| {
                    range.start.unwrap() <= number && number <= range.end.unwrap()
                }));
            }
        }
    }

    #[test]
    fn genuinely_newer_argument_oneof_is_missing_to_current_reader() {
        let future = newer::Envelope {
            protocol_major: 1,
            protocol_minor: 1,
            server_instance_id: vec![1; 16],
            attachment_id: vec![2; 16],
            message_id: 1,
            priority: newer::Priority::Control.into(),
            body: Some(newer::envelope::Body::Request(newer::Request {
                request_id: 33,
                operation: newer::OperationCode::OperationPaneNeighbor.into(),
                deadline_ms: 5_000,
                arguments: Some(newer::OperationArguments {
                    value: Some(newer::operation_arguments::Value::Future(
                        newer::FutureArguments {
                            value: "future".into(),
                        },
                    )),
                }),
            })),
        };
        let decoded = current::Envelope::decode(future.encode_to_vec().as_slice()).unwrap();
        let Some(current::envelope::Body::Request(request)) = decoded.body else {
            panic!("known request body must decode");
        };
        assert_eq!(
            request.operation,
            current::OperationCode::OperationPaneNeighbor as i32
        );
        assert!(request
            .arguments
            .is_some_and(|arguments| arguments.value.is_none()));
    }

    #[test]
    fn descriptor_keeps_envelope_numbers_and_reservations() {
        let bytes = include_bytes!("../../proto/generated/axis_link_v1_descriptor.bin");
        let set = prost_types::FileDescriptorSet::decode(bytes.as_slice()).unwrap();
        let file = set
            .file
            .iter()
            .find(|file| file.name.as_deref() == Some("axis_link_v1.proto"))
            .unwrap();
        let envelope = file
            .message_type
            .iter()
            .find(|message| message.name.as_deref() == Some("Envelope"))
            .unwrap();
        let fields: std::collections::BTreeMap<_, _> = envelope
            .field
            .iter()
            .map(|field| (field.name.as_deref().unwrap(), field.number.unwrap()))
            .collect();
        assert_eq!(fields["protocol_major"], 1);
        assert_eq!(fields["request"], 40);
        assert_eq!(fields["stream_data"], 52);
        assert_eq!(fields["presentation_frame"], 61);
        assert!(envelope
            .reserved_range
            .iter()
            .any(|range| { range.start == Some(1_000) && range.end == Some(536_870_912) }));
    }
}
