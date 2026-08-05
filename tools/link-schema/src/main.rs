use anyhow::{bail, Context, Result};
use heck::ToSnakeCase;
use prost::Message;
use prost_types::field_descriptor_proto::{Label, Type};
use prost_types::{DescriptorProto, EnumDescriptorProto, FieldDescriptorProto, FileDescriptorSet};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const OUTPUTS: &[&str] = &[
    "src/protocol/generated/axis.link.v1.rs",
    "src/protocol/generated/axis.link.v1.serde.rs",
    "src/protocol/generated/axis.link.v1.newer.rs",
    "proto/generated/axis_link_v1_descriptor.bin",
    "proto/generated/SHA256SUMS",
    "docs/next/schema/axis-link-v1.schema.json",
    "docs/next/schema/axis-link-v1-inventory-map.json",
    "docs/next/schema/axis-link-v1-architecture-allowlist.json",
    "docs/next/schema/fixtures/client-hello.bin",
    "docs/next/schema/fixtures/client-hello.json",
    "docs/next/schema/fixtures/pane-neighbor.json",
    "docs/next/AXIS_LINK_V1_PROTOCOL.md",
    "docs/next/AXIS_LINK_V1_SCHEMA_AUDIT.md",
];

fn main() -> Result<()> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .context("tool must live at tools/link-schema")?
        .to_path_buf();
    let mut check = false;
    let mut out_root = root.clone();
    let mut args = env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--check" => check = true,
            "--out-root" => {
                out_root = PathBuf::from(args.next().context("--out-root requires a path")?);
            }
            _ => bail!("unknown argument: {arg}"),
        }
    }

    if check {
        let stamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
        let temporary =
            env::temp_dir().join(format!("axis-link-schema-{}-{stamp}", std::process::id()));
        generate(&root, &temporary)?;
        let mut changed = Vec::new();
        for relative in OUTPUTS {
            let expected = root.join(relative);
            let actual = temporary.join(relative);
            if fs::read(&expected).ok() != fs::read(&actual).ok() {
                changed.push(*relative);
            }
        }
        let _ = fs::remove_dir_all(&temporary);
        if !changed.is_empty() {
            bail!(
                "Axis Link generated artifacts are stale:\n  {}\nrun `just link-schema`",
                changed.join("\n  ")
            );
        }
        println!(
            "Axis Link generated artifacts are current ({} files)",
            OUTPUTS.len()
        );
        return Ok(());
    }

    generate(&root, &out_root)?;
    println!(
        "generated Axis Link v1 schema artifacts under {}",
        out_root.display()
    );
    Ok(())
}

fn generate(source_root: &Path, out_root: &Path) -> Result<()> {
    let proto_dir = source_root.join("proto");
    let generated_dir = out_root.join("src/protocol/generated");
    let descriptor_path = out_root.join("proto/generated/axis_link_v1_descriptor.bin");
    for path in [
        &generated_dir,
        descriptor_path.parent().context("descriptor parent")?,
        &out_root.join("docs/next/schema/fixtures"),
    ] {
        fs::create_dir_all(path)?;
    }

    let protoc = protoc_bin_vendored::protoc_bin_path().context("locate vendored protoc")?;
    env::set_var("PROTOC", protoc);

    let mut config = prost_build::Config::new();
    config.out_dir(&generated_dir);
    config.file_descriptor_set_path(&descriptor_path);
    config
        .compile_protos(
            &[
                proto_dir.join("axis_link_v1.proto"),
                proto_dir.join("axis_link_v1_api.proto"),
            ],
            std::slice::from_ref(&proto_dir),
        )
        .context("compile authoritative Axis Link schema")?;

    let descriptor = fs::read(&descriptor_path)?;
    pbjson_build::Builder::new()
        .out_dir(&generated_dir)
        .register_descriptors(&descriptor)
        .context("register Axis Link descriptor for ProtoJSON")?
        .build(&[".axis.link.v1"])
        .context("generate canonical ProtoJSON implementations")?;

    let mut newer = prost_build::Config::new();
    newer.out_dir(&generated_dir);
    newer
        .compile_protos(
            &[proto_dir.join("fixtures/axis_link_v1_newer.proto")],
            std::slice::from_ref(&proto_dir),
        )
        .context("compile genuinely newer compatibility fixture")?;

    for name in [
        "axis.link.v1.rs",
        "axis.link.v1.serde.rs",
        "axis.link.v1.newer.rs",
    ] {
        normalize_text_file(&generated_dir.join(name))?;
    }

    let descriptor_set = FileDescriptorSet::decode(descriptor.as_slice())?;
    let contract: Value =
        serde_json::from_slice(&fs::read(proto_dir.join("axis_link_v1_contract.json"))?)?;
    let validation: Value =
        serde_json::from_slice(&fs::read(proto_dir.join("axis_link_v1_validation.json"))?)?;
    let inventory: Value = serde_json::from_slice(&fs::read(
        source_root.join("docs/next/communication-inventory.json"),
    )?)?;
    check_prior_compatibility(
        &FileDescriptorSet::decode(
            fs::read(proto_dir.join("fixtures/axis_link_v1_prior_descriptor.bin"))?.as_slice(),
        )?,
        &descriptor_set,
    )?;

    let schema = build_json_schema(&descriptor_set, &contract, &validation)?;
    write_json(
        &out_root.join("docs/next/schema/axis-link-v1.schema.json"),
        &schema,
    )?;

    let inventory_map = build_inventory_map(&inventory)?;
    write_json(
        &out_root.join("docs/next/schema/axis-link-v1-inventory-map.json"),
        &inventory_map,
    )?;
    let architecture = build_architecture_allowlist(&inventory)?;
    write_json(
        &out_root.join("docs/next/schema/axis-link-v1-architecture-allowlist.json"),
        &architecture,
    )?;

    write_external_fixtures(out_root)?;
    let audit = normalize_text(&build_schema_audit(&contract)?);
    fs::write(
        out_root.join("docs/next/AXIS_LINK_V1_SCHEMA_AUDIT.md"),
        &audit,
    )?;
    let schema_bytes = fs::read(out_root.join("docs/next/schema/axis-link-v1.schema.json"))?;
    let proto_bytes = fs::read(proto_dir.join("axis_link_v1.proto"))?;
    let api_proto_bytes = fs::read(proto_dir.join("axis_link_v1_api.proto"))?;
    let contract_bytes = fs::read(proto_dir.join("axis_link_v1_contract.json"))?;
    let hashes = format!(
        "{}  proto/axis_link_v1.proto\n{}  proto/axis_link_v1_api.proto\n{}  proto/axis_link_v1_contract.json\n{}  proto/generated/axis_link_v1_descriptor.bin\n{}  docs/next/schema/axis-link-v1.schema.json\n{}  docs/next/AXIS_LINK_V1_SCHEMA_AUDIT.md\n",
        sha256(&proto_bytes),
        sha256(&api_proto_bytes),
        sha256(&contract_bytes),
        sha256(&descriptor),
        sha256(&schema_bytes),
        sha256(audit.as_bytes()),
    );
    fs::write(out_root.join("proto/generated/SHA256SUMS"), hashes)?;

    let documentation = normalize_text(&build_documentation(
        source_root,
        &descriptor_set,
        &contract,
        &inventory_map,
        &architecture,
        &proto_bytes,
        &api_proto_bytes,
        &descriptor,
        &schema_bytes,
    )?);
    fs::write(
        out_root.join("docs/next/AXIS_LINK_V1_PROTOCOL.md"),
        documentation,
    )?;
    Ok(())
}

fn normalize_text(text: &str) -> String {
    let mut normalized = text
        .lines()
        .map(str::trim_end)
        .collect::<Vec<_>>()
        .join("\n");
    normalized.push('\n');
    normalized
}

fn normalize_text_file(path: &Path) -> Result<()> {
    fs::write(path, normalize_text(&fs::read_to_string(path)?))?;
    Ok(())
}

fn write_json(path: &Path, value: &Value) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut bytes = serde_json::to_vec_pretty(value)?;
    bytes.push(b'\n');
    fs::write(path, bytes)?;
    Ok(())
}

fn sha256(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn build_json_schema(
    descriptor: &FileDescriptorSet,
    contract: &Value,
    validation: &Value,
) -> Result<Value> {
    let defaults = contract.get("field_defaults").context("field_defaults")?;
    let overrides = contract
        .get("field_overrides")
        .and_then(Value::as_object)
        .context("field_overrides")?;
    let mut required = validation
        .get("required_fields")
        .and_then(Value::as_object)
        .context("required_fields")?
        .clone();
    required.extend(
        validation
            .get("nested_required_fields")
            .and_then(Value::as_object)
            .context("nested_required_fields")?
            .clone(),
    );
    let mut messages = BTreeMap::new();
    for file in &descriptor.file {
        let package = file.package.as_deref().unwrap_or_default();
        for message in &file.message_type {
            collect_messages(package, message, &mut messages);
        }
    }
    let mut definitions = Map::new();
    for file in &descriptor.file {
        let package = file.package.as_deref().unwrap_or_default();
        for enumeration in &file.enum_type {
            let full = qualify(package, enumeration.name.as_deref().unwrap_or_default());
            definitions.insert(full, enum_schema(enumeration));
        }
    }
    for (full, message) in &messages {
        if !message
            .options
            .as_ref()
            .is_some_and(|options| options.map_entry())
        {
            definitions.insert(
                full.clone(),
                message_schema(message, full, defaults, overrides, &required, &messages)?,
            );
        }
    }
    Ok(json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "$id": "https://axis.dev/schema/axis-link-v1.schema.json",
        "title": "Axis Link v1 canonical ProtoJSON",
        "description": "Generated from the committed descriptor plus explicit validation annotations. uint64/int64 are decimal strings, bytes are base64, enums use symbolic names, and unknown fields are rejected.",
        "$ref": "#/$defs/axis.link.v1.Envelope",
        "$defs": definitions,
    }))
}

fn collect_messages<'a>(
    prefix: &str,
    message: &'a DescriptorProto,
    output: &mut BTreeMap<String, &'a DescriptorProto>,
) {
    let full = qualify(prefix, message.name.as_deref().unwrap_or_default());
    output.insert(full.clone(), message);
    for nested in &message.nested_type {
        collect_messages(&full, nested, output);
    }
}

fn enum_schema(enumeration: &EnumDescriptorProto) -> Value {
    let values: Vec<Value> = enumeration
        .value
        .iter()
        .filter_map(|value| value.name.clone().map(Value::String))
        .collect();
    json!({"type":"string", "enum":values})
}

fn message_schema(
    message: &DescriptorProto,
    full_name: &str,
    defaults: &Value,
    overrides: &Map<String, Value>,
    required_annotations: &Map<String, Value>,
    messages: &BTreeMap<String, &DescriptorProto>,
) -> Result<Value> {
    let mut properties = Map::new();
    let mut oneofs: BTreeMap<i32, Vec<String>> = BTreeMap::new();
    for field in &message.field {
        let json_name = field
            .json_name
            .clone()
            .or_else(|| field.name.as_ref().map(|name| lower_camel(name)))
            .context("field name")?;
        let field_full = format!(".{full_name}.{}", field.name.as_deref().unwrap_or_default());
        let override_value = overrides.get(&field_full);
        properties.insert(
            json_name.clone(),
            field_schema(field, defaults, override_value, messages)?,
        );
        if !field.proto3_optional.unwrap_or(false) {
            if let Some(index) = field.oneof_index {
                oneofs.entry(index).or_default().push(json_name);
            }
        }
    }
    let one_of: Vec<Value> = oneofs
        .into_values()
        .filter(|fields| fields.len() > 1)
        .map(|fields| {
            let variants: Vec<Value> = fields
                .into_iter()
                .map(|field| json!({"required":[field]}))
                .collect();
            json!({"oneOf":variants})
        })
        .collect();
    let mut result = json!({
        "type":"object",
        "additionalProperties":false,
        "properties":properties,
    });
    if let Some(fields) = required_annotations
        .get(&format!(".{full_name}"))
        .and_then(Value::as_array)
    {
        let required = fields
            .iter()
            .filter_map(Value::as_str)
            .map(lower_camel)
            .map(Value::String)
            .collect();
        result
            .as_object_mut()
            .context("message object")?
            .insert("required".into(), Value::Array(required));
    }
    if !one_of.is_empty() {
        result
            .as_object_mut()
            .context("message object")?
            .insert("allOf".into(), Value::Array(one_of));
    }
    Ok(result)
}

fn field_schema(
    field: &FieldDescriptorProto,
    defaults: &Value,
    override_value: Option<&Value>,
    messages: &BTreeMap<String, &DescriptorProto>,
) -> Result<Value> {
    let field_type = Type::try_from(field.r#type.unwrap_or_default()).context("field type")?;
    if field.label == Some(Label::Repeated as i32) && field_type == Type::Message {
        let target = field
            .type_name
            .as_deref()
            .context("map field type")?
            .trim_start_matches('.');
        if let Some(entry) = messages.get(target).filter(|entry| {
            entry
                .options
                .as_ref()
                .is_some_and(|options| options.map_entry())
        }) {
            let key = entry.field.first().context("map key")?;
            if Type::try_from(key.r#type.unwrap_or_default())? != Type::String {
                bail!("ProtoJSON map key must be string: {target}");
            }
            let value = entry.field.get(1).context("map value")?;
            return Ok(json!({
                "type":"object",
                "maxProperties":override_value.and_then(|v| v.get("maxItems")).unwrap_or(&defaults["repeated_max_items"]),
                "additionalProperties":field_schema(value, defaults, None, messages)?,
            }));
        }
    }
    let mut schema = match field_type {
        Type::Double | Type::Float => json!({"type":"number"}),
        Type::Int64 | Type::Sint64 | Type::Sfixed64 => {
            json!({"type":"string", "pattern":"^-?[0-9]+$"})
        }
        Type::Uint64 | Type::Fixed64 => json!({"type":"string", "pattern":"^[0-9]+$"}),
        Type::Int32 | Type::Sint32 | Type::Sfixed32 => {
            json!({"type":"integer", "minimum":-2147483648_i64, "maximum":2147483647_i64})
        }
        Type::Uint32 | Type::Fixed32 => {
            json!({"type":"integer", "minimum":0, "maximum":4294967295_u64})
        }
        Type::Bool => json!({"type":"boolean"}),
        Type::String => {
            json!({"type":"string", "maxLength":defaults["string_max_bytes"], "x-axis-maxBytes":defaults["string_max_bytes"]})
        }
        Type::Bytes => {
            json!({"type":"string", "contentEncoding":"base64", "pattern":"^(?:[A-Za-z0-9+/]{4})*(?:[A-Za-z0-9+/]{2}==|[A-Za-z0-9+/]{3}=)?$", "x-axis-maxBytes":defaults["bytes_max_bytes"]})
        }
        Type::Enum | Type::Message => {
            let target = field
                .type_name
                .as_deref()
                .context("named field type")?
                .trim_start_matches('.');
            json!({"$ref":format!("#/$defs/{target}")})
        }
        Type::Group => bail!("groups are forbidden"),
    };
    if let Some(annotation) = override_value.and_then(Value::as_object) {
        let object = schema.as_object_mut().context("field schema object")?;
        for (key, value) in annotation {
            match key.as_str() {
                "minBytes" => {
                    object.insert("x-axis-minBytes".into(), value.clone());
                }
                "maxBytes" => {
                    object.insert("x-axis-maxBytes".into(), value.clone());
                }
                "maxItems" => {
                    object.insert("maxItems".into(), value.clone());
                }
                _ => {
                    object.insert(format!("x-axis-{key}"), value.clone());
                }
            }
        }
    }
    if field.label == Some(Label::Repeated as i32) {
        schema = json!({
            "type":"array",
            "maxItems": override_value.and_then(|v| v.get("maxItems")).unwrap_or(&defaults["repeated_max_items"]),
            "items":schema,
        });
    }
    Ok(schema)
}

fn check_prior_compatibility(prior: &FileDescriptorSet, current: &FileDescriptorSet) -> Result<()> {
    let mut prior_messages = BTreeMap::new();
    let mut current_messages = BTreeMap::new();
    for file in &prior.file {
        let package = file.package.as_deref().unwrap_or_default();
        for message in &file.message_type {
            collect_messages(package, message, &mut prior_messages);
        }
    }
    for file in &current.file {
        let package = file.package.as_deref().unwrap_or_default();
        for message in &file.message_type {
            collect_messages(package, message, &mut current_messages);
        }
    }
    for (name, old) in prior_messages {
        let Some(new) = current_messages.get(&name) else {
            continue;
        };
        let old_by_number: BTreeMap<i32, &FieldDescriptorProto> = old
            .field
            .iter()
            .filter_map(|field| field.number.map(|number| (number, field)))
            .collect();
        let new_by_number: BTreeMap<i32, &FieldDescriptorProto> = new
            .field
            .iter()
            .filter_map(|field| field.number.map(|number| (number, field)))
            .collect();
        for (number, field) in old_by_number {
            if let Some(replacement) = new_by_number.get(&number) {
                if field.r#type != replacement.r#type
                    || field.label != replacement.label
                    || field.type_name != replacement.type_name
                {
                    bail!("incompatible field {name} tag {number}");
                }
            } else if !new.reserved_range.iter().any(|range| {
                range.start.is_some_and(|start| start <= number)
                    && range.end.is_some_and(|end| number < end)
            }) {
                bail!("removed field {name} tag {number} is not reserved");
            }
        }
        for field in &new.field {
            let number = field.number.unwrap_or_default();
            if old.reserved_range.iter().any(|range| {
                range.start.is_some_and(|start| start <= number)
                    && range.end.is_some_and(|end| number < end)
            }) {
                bail!("new field {name} reuses prior reserved tag {number}");
            }
        }
    }
    Ok(())
}

fn qualify(package: &str, name: &str) -> String {
    if package.is_empty() {
        name.to_string()
    } else {
        format!("{package}.{name}")
    }
}

fn lower_camel(name: &str) -> String {
    let mut output = String::new();
    let mut uppercase = false;
    for (index, character) in name.chars().enumerate() {
        if character == '_' {
            uppercase = true;
        } else if uppercase {
            output.extend(character.to_uppercase());
            uppercase = false;
        } else if index == 0 {
            output.extend(character.to_lowercase());
        } else {
            output.push(character);
        }
    }
    output
}

fn build_inventory_map(inventory: &Value) -> Result<Value> {
    let entries = inventory
        .get("entries")
        .and_then(Value::as_object)
        .context("inventory entries")?;
    let mut mappings = Map::new();
    let api_operations = entries
        .values()
        .filter(|entry| entry.get("kind").and_then(Value::as_str) == Some("api_method"))
        .filter_map(|entry| entry.get("item").and_then(Value::as_str))
        .map(|item| {
            format!(
                "OperationCode.OPERATION_{}",
                item.to_snake_case().to_uppercase()
            )
        })
        .collect::<Vec<_>>()
        .join("|");
    let plugin_operations = api_operations
        .split('|')
        .filter(|operation| operation.contains("OPERATION_PLUGIN_"))
        .collect::<Vec<_>>()
        .join("|");
    let control_operations = [
        "OPERATION_SESSION_CREATE",
        "OPERATION_SESSION_DELETE",
        "OPERATION_SESSION_RESET",
        "OPERATION_SESSION_START",
        "OPERATION_SESSION_STOP",
    ]
    .map(|operation| format!("OperationCode.{operation}"))
    .join("|");
    let logical_surfaces: BTreeMap<&str, String> = BTreeMap::from([
        ("bootstrap_installer", "exception.bootstrap.AXIS_BOOTSTRAP/1".into()),
        ("control_plane", control_operations),
        ("effects", "ClientEffect.browser_open|ClientEffect.clipboard|ClientEffect.window_title|ClientEffect.notification".into()),
        ("full_tui", "Envelope.presentation_baseline|Envelope.presentation_frame|Envelope.presentation_control|Envelope.input_batch".into()),
        ("pane_listener_projection", "Domain.DOMAIN_PORT_CATALOG|Snapshot.port_catalog|Delta.port_catalog".into()),
        ("platform_effect_helpers", "in_process.client_effect_runtime".into()),
        ("plugin_integration", format!("{plugin_operations}|Domain.DOMAIN_PLUGINS")),
        ("reconnect", "Envelope.reconnect_nonce_issue|Envelope.reconnect_accept|Envelope.reconnect_result".into()),
        ("remote_carriers", "transport.raw_axis_link_frames".into()),
        ("runtime_api_client", api_operations),
        ("semantic_ansi_kitty", "PresentationEncoding.PRESENTATION_ENCODING_SEMANTIC_CELLS|PresentationEncoding.PRESENTATION_ENCODING_ANSI_BYTES|StreamOpen.graphics_blob".into()),
        ("terminal_attach", "PresentationControl.terminal_attach|PresentationControl.terminal_observe|PresentationControl.terminal_takeover".into()),
        ("terminal_input_scroll_resize", "Envelope.input_batch|StreamOpen.terminal_input".into()),
    ]);
    for (stable_id, entry) in entries {
        let kind = entry
            .get("kind")
            .and_then(Value::as_str)
            .context("inventory kind")?;
        let item = entry
            .get("item")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let target = match kind {
            "api_method" => format!(
                "request.operation.OPERATION_{}",
                item.to_snake_case().to_uppercase()
            ),
            "api_result" => format!(
                "response.result.RESULT_{}",
                item.to_snake_case().to_uppercase()
            ),
            "api_event" | "api_subscription" | "subscription_event_kind" => {
                event_target(item)?.to_string()
            }
            "control_plane_operation" => {
                format!("request.operation.OPERATION_{}", control_operation(item))
            }
            "attachment_state" => format!("attachment_state.{}", item.to_snake_case()),
            "logical_surface" => logical_surfaces
                .get(item)
                .context("unmapped logical surface")?
                .to_string(),
            "semantic_type" => format!("schema_input.supporting_type.{}", item),
            "source_site" => source_target(entry)?,
            other => bail!("unknown inventory kind {other}"),
        };
        mappings.insert(stable_id.clone(), json!({
            "kind":kind,
            "classification":entry.get("classification").cloned().unwrap_or_else(|| json!("SCHEMA_INPUT")),
            "target":target,
            "disposition":entry.get("disposition").cloned().unwrap_or_else(|| json!("supporting type declaration")),
        }));
    }
    Ok(json!({
        "version":1,
        "source_inventory_version":inventory.get("version"),
        "entry_count":mappings.len(),
        "unmapped_count":0,
        "mappings":mappings,
    }))
}

fn source_target(entry: &Value) -> Result<String> {
    let classification = entry
        .get("classification")
        .and_then(Value::as_str)
        .context("source classification")?;
    let primitive = entry
        .get("primitive")
        .and_then(Value::as_str)
        .unwrap_or("site");
    Ok(match classification {
        "LINK_CONTROL" | "LINK_REQUEST" | "LINK_STATE" | "LINK_STREAM" | "LINK_PRESENTATION"
        | "TRANSPORT_ONLY" => "axis.link.v1.carrier".into(),
        "BOOTSTRAP_EXCEPTION" => format!("exception.bootstrap.{primitive}"),
        "SERVER_HANDOFF_EXCEPTION" => format!("exception.server_handoff.{primitive}"),
        "ADMINISTRATIVE_EXCEPTION" => format!("exception.administrative.{primitive}"),
        "IN_PROCESS_NO_BOUNDARY" => format!("in_process.{primitive}"),
        "DELETE" => bail!("deleted communication site remains in production inventory"),
        other => bail!("unknown source classification {other}"),
    })
}

fn event_target(item: &str) -> Result<&'static str> {
    Ok(match item {
        "AttentionCleared" => "Delta.attention.AttentionDelta.removed_ids",
        "AttentionRaised" | "AttentionUpdated" => "Delta.attention.AttentionDelta.upserted",
        "LayoutUpdated" => "Delta.panes.PaneDelta.upserted",
        "PaneClosed" => "Delta.panes.PaneDelta.removed_ids",
        "PaneOutputChanged" => "Delta.terminals.TerminalDelta.upserted",
        "PaneTcpListenersChanged" => "Delta.port_catalog.PortCatalogDelta",
        "PaneOutputMatched" => "ResultCode.RESULT_OUTPUT_MATCHED",
        "PaneScrollChanged" | "ScrollChanged" => "Delta.terminals.TerminalDelta.upserted",
        item if item.starts_with("Pane") => "Delta.panes.PaneDelta.upserted",
        "TabClosed" => "Delta.tabs.TabDelta.removed_ids",
        item if item.starts_with("Tab") => "Delta.tabs.TabDelta.upserted",
        "WorkspaceClosed" => "Delta.workspaces.WorkspaceDelta.removed_ids",
        item if item.starts_with("Workspace") => "Delta.workspaces.WorkspaceDelta.upserted",
        "WorktreeRemoved" => "Delta.workspaces.WorkspaceDelta.removed_worktree_ids",
        item if item.starts_with("Worktree") => {
            "Delta.workspaces.WorkspaceDelta.worktrees_upserted"
        }
        other => bail!("unmapped subscription event {other}"),
    })
}

fn control_operation(item: &str) -> String {
    match item {
        "AddConnection" => "CONNECTION_ADD".into(),
        "CreateSession" => "SESSION_CREATE".into(),
        "DefaultSession" => "SESSION_DEFAULT".into(),
        "DeleteSession" => "SESSION_DELETE".into(),
        "Refresh" => "SESSION_REFRESH".into(),
        "ResetSession" => "SESSION_RESET".into(),
        "StartSession" => "SESSION_START".into(),
        "StopSession" => "SESSION_STOP".into(),
        _ => item.to_snake_case().to_uppercase(),
    }
}

fn build_architecture_allowlist(inventory: &Value) -> Result<Value> {
    let entries = inventory
        .get("entries")
        .and_then(Value::as_object)
        .context("inventory entries")?;
    let mut sites = Map::new();
    for (stable_id, entry) in entries {
        if entry.get("kind").and_then(Value::as_str) != Some("source_site") {
            continue;
        }
        sites.insert(
            stable_id.clone(),
            json!({
                "path":entry.get("path"),
                "symbol":entry.get("symbol"),
                "primitive":entry.get("primitive"),
                "current_classification":entry.get("classification"),
                "final_target":source_target(entry)?,
                "owner":entry.get("owner"),
                "reason":entry.get("reason"),
            }),
        );
    }
    for (stable_id, site) in &sites {
        let target = site["final_target"]
            .as_str()
            .context("architecture final_target")?;
        let classification = site["current_classification"]
            .as_str()
            .context("architecture classification")?;
        if target.starts_with("migration.")
            || target.starts_with("explicit_removal.")
            || target.starts_with("transport.raw_")
        {
            bail!("provisional architecture target remains at {stable_id}: {target}");
        }
        if classification != "BOOTSTRAP_EXCEPTION"
            && classification != "SERVER_HANDOFF_EXCEPTION"
            && classification != "ADMINISTRATIVE_EXCEPTION"
            && classification != "IN_PROCESS_NO_BOUNDARY"
            && target != "axis.link.v1.carrier"
        {
            bail!("noncanonical production client-server target at {stable_id}: {target}");
        }
    }
    Ok(json!({
        "version":1,
        "deny_by_default":true,
        "site_count":sites.len(),
        "final_client_server_allowlist":["axis.link.v1.carrier"],
        "exceptions":["finite bootstrap grammar", "server-server Unix descriptor handoff", "finite administrative update filesystem and journal operations"],
        "sites":sites,
    }))
}

fn write_external_fixtures(out_root: &Path) -> Result<()> {
    let mut envelope = Vec::new();
    put_varint_field(&mut envelope, 1, 1);
    put_bytes_field(&mut envelope, 3, &[0x11; 16]);
    put_bytes_field(&mut envelope, 4, &[0x22; 16]);
    put_varint_field(&mut envelope, 5, 1);
    put_varint_field(&mut envelope, 6, 1);
    let mut request = Vec::new();
    put_varint_field(&mut request, 1, 1);
    put_varint_field(&mut request, 2, 51);
    put_varint_field(&mut request, 3, 5000);
    put_bytes_field(&mut request, 5, &[0x0a, 0x00]);
    put_bytes_field(&mut envelope, 40, &request);
    let mut framed = (envelope.len() as u32).to_be_bytes().to_vec();
    framed.extend(envelope);
    fs::write(
        out_root.join("docs/next/schema/fixtures/client-hello.bin"),
        framed,
    )?;
    let fixture = json!({
        "protocolMajor":1,
        "serverInstanceId":"EREREREREREREREREREREQ==",
        "attachmentId":"IiIiIiIiIiIiIiIiIiIiIg==",
        "messageId":"1",
        "priority":"PRIORITY_CONTROL",
        "request":{"requestId":"1","operation":"OPERATION_PING","deadlineMs":5000,"arguments":{"empty":{}}}
    });
    write_json(
        &out_root.join("docs/next/schema/fixtures/client-hello.json"),
        &fixture,
    )?;
    write_json(
        &out_root.join("docs/next/schema/fixtures/pane-neighbor.json"),
        &json!({
            "protocolMajor":1,
            "serverInstanceId":"EREREREREREREREREREREQ==",
            "attachmentId":"IiIiIiIiIiIiIiIiIiIiIg==",
            "messageId":"2",
            "priority":"PRIORITY_RESPONSE_STATE",
            "request":{
                "requestId":"33",
                "operation":"OPERATION_PANE_NEIGHBOR",
                "deadlineMs":5000,
                "arguments":{
                    "paneNeighbor":{
                        "target":{"paneId":"pane-7"},
                        "direction":"DIRECTION_LEFT"
                    }
                }
            }
        }),
    )
}

fn put_varint_field(output: &mut Vec<u8>, number: u32, value: u64) {
    put_varint(output, u64::from(number) << 3);
    put_varint(output, value);
}
fn put_bytes_field(output: &mut Vec<u8>, number: u32, value: &[u8]) {
    put_varint(output, (u64::from(number) << 3) | 2);
    put_varint(output, value.len() as u64);
    output.extend_from_slice(value);
}
fn put_varint(output: &mut Vec<u8>, mut value: u64) {
    while value >= 0x80 {
        output.push((value as u8) | 0x80);
        value >>= 7;
    }
    output.push(value as u8);
}

fn build_schema_audit(contract: &Value) -> Result<String> {
    let summary = contract
        .get("operation_schema_audit")
        .context("operation_schema_audit")?;
    let operations = contract["operations"].as_array().context("operations")?;
    if operations.len() != summary["operation_count"].as_u64().unwrap_or_default() as usize {
        bail!("schema audit operation count does not match operation matrix");
    }
    let mut output = String::from(
        "# Axis Link v1 operation schema audit\n\nStatus: **ratified and implemented as a pre-release correction**\n\n",
    );
    output.push_str(summary["rule"].as_str().unwrap_or_default());
    output.push_str("\n\nSources: `docs/next/communication-inventory.json`, its captured supporting type declarations, `docs/next/api/axis-api.schema.json`, `proto/axis_link_v1.proto`, and `proto/axis_link_v1_contract.json`.\n\n");
    output.push_str(&format!(
        "Audited operations: **{}**; captured legacy API methods: **{}**; corrections: **{}**.\n\n",
        operations.len(),
        summary["legacy_operation_count"]
            .as_u64()
            .unwrap_or_default(),
        summary["corrected_operations"]
            .as_array()
            .map_or(0, Vec::len)
    ));
    output.push_str("| # | Operation | Legacy method / params | Link argument arm and exact mask | Result code / body | Verdict | Finding |\n|---:|---|---|---|---|---|---|\n");
    for (index, operation) in operations.iter().enumerate() {
        let audit = operation
            .get("schema_audit")
            .context("operation schema_audit")?;
        let legacy_method = audit["legacy_method"].as_str().unwrap_or("Link-native");
        let legacy_type = audit["legacy_params_type"].as_str().unwrap_or("-");
        let legacy_fields = audit["legacy_params_fields"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join(", ");
        let argument_fields = operation["argument_fields"]
            .as_array()
            .context("operation argument_fields")?
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join(", ");
        let result_value = audit["api_result_variant"].as_str().map_or_else(
            || {
                operation["result_value"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string()
            },
            |variant| format!("api.{variant}"),
        );
        output.push_str(&format!(
            "| {} | `{}` | `{legacy_method}` / `{legacy_type}`: `{legacy_fields}` | `{}`: `{argument_fields}` | `{}` / `{result_value}` | **{}** | {} |\n",
            index + 1,
            operation["name"].as_str().unwrap_or_default(),
            operation["arguments"].as_str().unwrap_or_default(),
            operation["result"].as_str().unwrap_or_default(),
            audit["status"].as_str().unwrap_or_default(),
            audit["finding"]
                .as_str()
                .unwrap_or_default()
                .replace('|', "\\|"),
        ));
    }
    output.push_str("\n## Amendment compatibility\n\nExisting field numbers remain unchanged. New dedicated request oneof arms use 24-28 and closed `ApiOperationArguments` uses 29; new dedicated result oneof arms use 30-38 and closed `ApiOperationResult` uses 39. Prior reserved ranges now begin at 30 and 40 respectively. `PaneState` adds fields 8-12 and reserves 13-31. This is a pre-release v1 semantic correction: peers using superseded generic argument/result bodies receive `INVALID_ARGUMENT`; no released wire contract is affected. Unknown newer oneof and enum behavior remains governed by the compatibility tests.\n");
    Ok(output)
}

fn build_documentation(
    source_root: &Path,
    descriptor: &FileDescriptorSet,
    contract: &Value,
    inventory_map: &Value,
    architecture: &Value,
    proto: &[u8],
    api_proto: &[u8],
    descriptor_bytes: &[u8],
    schema: &[u8],
) -> Result<String> {
    let template =
        fs::read_to_string(source_root.join("docs/next/AXIS_LINK_V1_PROTOCOL.template.md"))?;
    let mut output = template;
    output.push_str("\n## Generated schema identity\n\n");
    output.push_str("| Artifact | SHA-256 |\n|---|---|\n");
    output.push_str(&format!(
        "| `proto/axis_link_v1.proto` | `{}` |\n",
        sha256(proto)
    ));
    output.push_str(&format!(
        "| `proto/axis_link_v1_api.proto` | `{}` |\n",
        sha256(api_proto)
    ));
    output.push_str(&format!(
        "| descriptor set | `{}` |\n",
        sha256(descriptor_bytes)
    ));
    output.push_str(&format!("| public JSON Schema | `{}` |\n", sha256(schema)));

    output.push_str("\n## Exact field-number and reservation table\n\n");
    output.push_str(
        "| Message | Field | Number | Cardinality | Type | Oneof |\n|---|---|---:|---|---|---|\n",
    );
    for file in &descriptor.file {
        let package = file.package.as_deref().unwrap_or_default();
        for message in &file.message_type {
            let name = qualify(package, message.name.as_deref().unwrap_or_default());
            for field in &message.field {
                let cardinality = if field.label == Some(Label::Repeated as i32) {
                    "repeated"
                } else if field.proto3_optional.unwrap_or(false) {
                    "optional"
                } else {
                    "singular"
                };
                let oneof = field
                    .oneof_index
                    .and_then(|index| message.oneof_decl.get(index as usize))
                    .and_then(|decl| decl.name.as_deref())
                    .unwrap_or("-");
                output.push_str(&format!(
                    "| `{name}` | `{}` | {} | {cardinality} | `{}` | `{oneof}` |\n",
                    field.name.as_deref().unwrap_or_default(),
                    field.number.unwrap_or_default(),
                    field_type_name(field)
                ));
            }
            for range in &message.reserved_range {
                output.push_str(&format!(
                    "| `{name}` | **reserved** | {}..{} (end exclusive) | - | - | - |\n",
                    range.start.unwrap_or_default(),
                    range.end.unwrap_or_default()
                ));
            }
        }
    }

    output.push_str("\n## Closed enum table\n\n| Enum | Symbol | Value |\n|---|---|---:|\n");
    for file in &descriptor.file {
        let package = file.package.as_deref().unwrap_or_default();
        for enumeration in &file.enum_type {
            let name = qualify(package, enumeration.name.as_deref().unwrap_or_default());
            for value in &enumeration.value {
                output.push_str(&format!(
                    "| `{name}` | `{}` | {} |\n",
                    value.name.as_deref().unwrap_or_default(),
                    value.number.unwrap_or_default()
                ));
            }
            for range in &enumeration.reserved_range {
                output.push_str(&format!(
                    "| `{name}` | **reserved** | {}..={} |\n",
                    range.start.unwrap_or_default(),
                    range.end.unwrap_or_default()
                ));
            }
        }
    }

    append_operation_table(&mut output, contract)?;
    append_matrix(
        &mut output,
        "Validation failure matrix",
        &["Failure", "Outcome", "Code", "Exact handling"],
        contract["validation_failures"]
            .as_array()
            .context("validation failures")?,
        &["failure", "outcome", "code", "detail"],
    )?;
    append_tuple_matrix(
        &mut output,
        "Exhaustive envelope body direction and attachment-state matrix",
        &[
            "Body",
            "Legal sender",
            "Legal attachment/handoff state",
            "Every wrong direction",
        ],
        &contract["body_direction_matrix"],
    )?;
    append_tuple_matrix(
        &mut output,
        "Attachment transition matrix",
        &["From", "Event/race", "To/action"],
        &contract["attachment_transitions"],
    )?;
    append_tuple_matrix(
        &mut output,
        "Request transition and cancellation matrix",
        &["From", "Event/race", "To/action"],
        &contract["request_transitions"],
    )?;
    append_tuple_matrix(
        &mut output,
        "Stream transition matrix",
        &["From", "Event/race", "To/action"],
        &contract["stream_transitions"],
    )?;
    append_tuple_matrix(
        &mut output,
        "Exhaustive stream body × state/direction matrix",
        &[
            "Body",
            "Legal states",
            "Legal sender",
            "Success",
            "Every other case",
        ],
        &contract["stream_state_body_matrix"],
    )?;
    append_tuple_matrix(
        &mut output,
        "Server handoff transition and race matrix",
        &["From", "Event/race", "To/action"],
        &contract["handoff_transitions"],
    )?;
    append_grant_tables(&mut output, contract)?;
    append_bounds(&mut output, descriptor, contract)?;
    append_tuple_matrix(
        &mut output,
        "State ownership table",
        &["Owner", "Location", "Facts/services", "Invariant"],
        &contract["state_ownership"],
    )?;
    append_tuple_matrix(
        &mut output,
        "Presentation encoding, baseline, and graphics table",
        &["Encoding", "Baseline", "Frame", "Recovery", "Graphics"],
        &contract["presentation"],
    )?;
    append_tuple_matrix(
        &mut output,
        "Platform carrier and replacement table",
        &[
            "Platform",
            "Carrier",
            "Replacement",
            "Port discovery",
            "Endpoint override",
        ],
        &contract["platforms"],
    )?;
    append_bootstrap(&mut output, contract)?;
    append_update(&mut output, contract)?;
    append_tuple_matrix(
        &mut output,
        "Update transaction, fsync, recovery, and rollback matrix",
        &[
            "From",
            "Event/fence",
            "Durable next action",
            "Failure/recovery",
        ],
        &contract["update_transitions"],
    )?;

    output.push_str("\n## Architecture allowlist summary\n\n");
    output.push_str(&format!("Deny by default: **true**. Reviewed physical sites: **{}**. Final client/server allowlist contains only the Axis Link framed carrier. Bootstrap and server-server handoff are the only protocol exceptions; PTY/platform internals, in-process paths, and tests are separate categories. The exact checked list is `docs/next/schema/axis-link-v1-architecture-allowlist.json`.\n", architecture["site_count"]));

    output.push_str("\n## Complete current-surface migration matrix\n\n");
    output.push_str("Every inventory record is mapped; mappings are exact strings consumed by schema tests. `SCHEMA_INPUT` rows are supporting declarations, not additional wire surfaces.\n\n");
    output.push_str(
        "| Stable inventory ID | Kind | Current class | Final closed target |\n|---|---|---|---|\n",
    );
    let mappings = inventory_map["mappings"]
        .as_object()
        .context("inventory mappings")?;
    for (id, mapping) in mappings {
        output.push_str(&format!(
            "| `{id}` | `{}` | `{}` | `{}` |\n",
            mapping["kind"].as_str().unwrap_or_default(),
            mapping["classification"].as_str().unwrap_or_default(),
            mapping["target"].as_str().unwrap_or_default()
        ));
    }
    output.push_str(&format!(
        "\nMatrix count: **{}** records, **0** unmapped.\n",
        mappings.len()
    ));
    Ok(output)
}

fn field_type_name(field: &FieldDescriptorProto) -> String {
    match Type::try_from(field.r#type.unwrap_or_default()) {
        Ok(Type::Message | Type::Enum) => field.type_name.clone().unwrap_or_default(),
        Ok(value) => format!("{value:?}").to_ascii_lowercase(),
        Err(_) => "invalid".into(),
    }
}

fn append_operation_table(output: &mut String, contract: &Value) -> Result<()> {
    output.push_str(
        "\n## Complete operation, capability, argument, result, status, and domain table\n\n",
    );
    output.push_str("Argument variants are closed `OperationArguments` oneof arms and the listed field paths are the only legal fields for that operation. Any operation/argument mismatch or extra field is `INVALID_ARGUMENT`; an unknown operation is `UNSUPPORTED_OPERATION`.\n\n");
    output.push_str("| Operation | Inventory item | Capability | Exact roles | Argument and exact fields | Result/value | Allowed terminal errors | Domain | Idempotent | Deadline ms | Handoff | Commit point |\n|---|---|---|---|---|---|---|---|---:|---:|---|---|\n");
    for operation in contract["operations"].as_array().context("operations")? {
        let roles = operation["roles"]
            .as_array()
            .context("operation roles")?
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join(", ");
        let argument_fields = operation["argument_fields"]
            .as_array()
            .context("operation argument fields")?
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join(", ");
        let allowed_errors = operation["allowed_errors"]
            .as_array()
            .context("operation allowed errors")?
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join(", ");
        let result_value = operation["schema_audit"]["api_result_variant"]
            .as_str()
            .map_or_else(
                || {
                    operation["result_value"]
                        .as_str()
                        .unwrap_or_default()
                        .to_string()
                },
                |variant| format!("api.{variant}"),
            );
        output.push_str(&format!(
            "| `{}` | `{}` | `{}` | `{roles}` | `{}`: `{argument_fields}` | `{}` / `{result_value}` | `{allowed_errors}` | `{}` | {} | {} | `{}` | {} |\n",
            operation["name"].as_str().unwrap_or_default(),
            operation["inventory_item"].as_str().unwrap_or_default(),
            operation["capability"].as_str().unwrap_or_default(),
            operation["arguments"].as_str().unwrap_or_default(),
            operation["result"].as_str().unwrap_or_default(),
            operation["domain"].as_str().unwrap_or_default(),
            operation["idempotent"],
            operation["deadline_ms"],
            operation["handoff"].as_str().unwrap_or_default(),
            operation["commit_point"].as_str().unwrap_or_default()
        ));
    }
    Ok(())
}

fn append_matrix(
    output: &mut String,
    title: &str,
    headers: &[&str],
    rows: &[Value],
    keys: &[&str],
) -> Result<()> {
    output.push_str(&format!(
        "\n## {title}\n\n| {} |\n|{}|\n",
        headers.join(" | "),
        headers.iter().map(|_| "---").collect::<Vec<_>>().join("|")
    ));
    for row in rows {
        output.push_str("| ");
        output.push_str(
            &keys
                .iter()
                .map(|key| row[*key].as_str().unwrap_or_default().replace('|', "\\|"))
                .collect::<Vec<_>>()
                .join(" | "),
        );
        output.push_str(" |\n");
    }
    Ok(())
}

fn append_tuple_matrix(
    output: &mut String,
    title: &str,
    headers: &[&str],
    rows: &Value,
) -> Result<()> {
    output.push_str(&format!(
        "\n## {title}\n\n| {} |\n|{}|\n",
        headers.join(" | "),
        headers.iter().map(|_| "---").collect::<Vec<_>>().join("|")
    ));
    for row in rows.as_array().context("tuple rows")? {
        let cells = row.as_array().context("tuple row")?;
        output.push_str("| ");
        output.push_str(
            &cells
                .iter()
                .map(|cell| cell.as_str().unwrap_or_default().replace('|', "\\|"))
                .collect::<Vec<_>>()
                .join(" | "),
        );
        output.push_str(" |\n");
    }
    Ok(())
}

fn append_grant_tables(output: &mut String, contract: &Value) -> Result<()> {
    let roles = contract["roles"].as_object().context("roles")?;
    let capabilities: BTreeSet<&str> = roles
        .values()
        .flat_map(|value| value.as_array().into_iter().flatten())
        .filter_map(Value::as_str)
        .collect();
    output.push_str("\n## Default-deny role × capability grant matrix\n\n| Capability | ");
    output.push_str(&roles.keys().cloned().collect::<Vec<_>>().join(" | "));
    output.push_str(" |\n|---|");
    output.push_str(&roles.keys().map(|_| "---|").collect::<String>());
    output.push('\n');
    for capability in capabilities {
        output.push_str(&format!("| `{capability}` | "));
        output.push_str(
            &roles
                .values()
                .map(|grants| {
                    if grants.as_array().is_some_and(|items| {
                        items.iter().any(|item| item.as_str() == Some(capability))
                    }) {
                        "grant"
                    } else {
                        "deny"
                    }
                })
                .collect::<Vec<_>>()
                .join(" | "),
        );
        output.push_str(" |\n");
    }
    output.push_str("\nCapabilities are non-delegable. Revocation cancels owned requests/streams/mappings. Operation authorization is the conjunction of ACTIVE attachment state, the operation row's allowed role, its currently granted required capability, and its role-domain grant; every missing conjunct denies. In particular, AUTOMATION's broad runtime capability never grants FULL_APP-only title or notification operations.\n");

    output.push_str("\n### Role × domain grants\n\n| Role | Exact domains |\n|---|---|\n");
    for (role, domains) in contract["domain_grants"]
        .as_object()
        .context("domain grants")?
    {
        output.push_str(&format!(
            "| `{role}` | {} |\n",
            domains
                .as_array()
                .context("domains")?
                .iter()
                .filter_map(Value::as_str)
                .map(|value| format!("`{value}`"))
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    output.push_str(
        "\n### Role × stream-purpose grants\n\n| Role | Exact stream purposes |\n|---|---|\n",
    );
    for (role, streams) in contract["stream_grants"]
        .as_object()
        .context("stream grants")?
    {
        output.push_str(&format!(
            "| `{role}` | {} |\n",
            streams
                .as_array()
                .context("streams")?
                .iter()
                .filter_map(Value::as_str)
                .map(|value| format!("`{value}`"))
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    output.push_str("\n### Stream purpose × direction authorization\n\n| Purpose | Direction | Allowed roles | Required capability |\n|---|---|---|---|\n");
    for row in contract["stream_authorization"]
        .as_array()
        .context("stream authorization")?
    {
        let roles = row["roles"]
            .as_array()
            .context("stream authorization roles")?
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join(", ");
        output.push_str(&format!(
            "| `{}` | `{}` | `{roles}` | `{}` |\n",
            row["purpose"].as_str().unwrap_or_default(),
            row["direction"].as_str().unwrap_or_default(),
            row["capability"].as_str().unwrap_or_default(),
        ));
    }
    output.push_str("\nStream authorization requires the ACTIVE attachment, an allowed role, the exact currently granted capability, and the role's stream-purpose grant. Every other role/purpose/direction combination denies before allocation.\n");
    Ok(())
}

fn append_bounds(
    output: &mut String,
    descriptor: &FileDescriptorSet,
    contract: &Value,
) -> Result<()> {
    output.push_str("\n## Every variable field and aggregate bound\n\n");
    output.push_str("All arithmetic is checked and admission rejects before allocation. Defaults below are normative unless an exact override is listed.\n\n");
    output.push_str("| Field | Kind | Bound |\n|---|---|---|\n");
    let defaults = &contract["field_defaults"];
    let overrides = contract["field_overrides"]
        .as_object()
        .context("field overrides")?;
    for file in &descriptor.file {
        let package = file.package.as_deref().unwrap_or_default();
        for message in &file.message_type {
            let name = qualify(package, message.name.as_deref().unwrap_or_default());
            for field in &message.field {
                let field_type = Type::try_from(field.r#type.unwrap_or_default())?;
                let repeated = field.label == Some(Label::Repeated as i32);
                if !repeated && !matches!(field_type, Type::String | Type::Bytes) {
                    continue;
                }
                let full = format!(".{name}.{}", field.name.as_deref().unwrap_or_default());
                let exact = overrides.get(&full);
                let mut bounds = Vec::new();
                if repeated {
                    bounds.push(format!(
                        "maxItems={}",
                        exact
                            .and_then(|v| v.get("maxItems"))
                            .unwrap_or(&defaults["repeated_max_items"])
                    ));
                }
                if matches!(field_type, Type::String | Type::Bytes) {
                    let default = if field_type == Type::String {
                        &defaults["string_max_bytes"]
                    } else {
                        &defaults["bytes_max_bytes"]
                    };
                    bounds.push(format!(
                        "maxBytes={}",
                        exact.and_then(|v| v.get("maxBytes")).unwrap_or(default)
                    ));
                    if let Some(minimum) = exact.and_then(|v| v.get("minBytes")) {
                        bounds.push(format!("minBytes={minimum}"));
                    }
                }
                output.push_str(&format!(
                    "| `{full}` | `{:?}{}` | {} |\n",
                    field_type,
                    if repeated { " repeated" } else { "" },
                    bounds.join(", ")
                ));
            }
        }
    }
    output.push_str("\n### Queue, subscription, memory, disk, timeout, and server aggregate bounds\n\n| Bound | Value | Unit | Exact enforcement |\n|---|---:|---|---|\n");
    for limit in contract["system_limits"]
        .as_array()
        .context("system limits")?
    {
        output.push_str(&format!(
            "| `{}` | {} | {} | {} |\n",
            limit["name"].as_str().unwrap_or_default(),
            limit["value"],
            limit["unit"].as_str().unwrap_or_default(),
            limit["enforcement"].as_str().unwrap_or_default()
        ));
    }
    Ok(())
}

fn append_bootstrap(output: &mut String, contract: &Value) -> Result<()> {
    let bootstrap = &contract["bootstrap"];
    let strings = |key: &str| -> Result<String> {
        Ok(bootstrap[key]
            .as_array()
            .with_context(|| format!("bootstrap {key}"))?
            .iter()
            .filter_map(Value::as_str)
            .map(|value| format!("`{value}`"))
            .collect::<Vec<_>>()
            .join(", "))
    };
    output.push_str("\n## Finite bootstrap grammar and fixed templates\n\n");
    output.push_str(&format!(
        "State machine: `{}`. Closed target OS: {}. Closed target architecture: {}. Closed channels: {}.\n\n",
        bootstrap["states"]
            .as_array()
            .context("bootstrap states")?
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join(" -> "),
        strings("target_os")?,
        strings("target_arch")?,
        strings("channels")?,
    ));
    output.push_str("Allowed fixed command templates (only the shown allowlisted target and enum tokens vary):\n\n```text\n");
    for template in bootstrap["templates"]
        .as_array()
        .context("bootstrap templates")?
    {
        output.push_str(template.as_str().unwrap_or_default());
        output.push('\n');
    }
    output.push_str("```\n\n");
    output.push_str(&format!(
        "Input framing: {}. Signature envelope: {}.\n\n",
        bootstrap["stdin_framing"].as_str().unwrap_or_default(),
        bootstrap["signature_envelope"].as_str().unwrap_or_default(),
    ));
    output.push_str("Stdout grammar:\n\n```text\nAXIS_BOOTSTRAP/1 STATE <closed-state>\nAXIS_BOOTSTRAP/1 READY <u32-major> <u32-minor>\nAXIS_BOOTSTRAP/1 ERROR <closed-stable-code>\n```\n\n");
    append_tuple_matrix(
        output,
        "Bootstrap stable errors and process status",
        &["Stable code", "Exit status"],
        &bootstrap["stable_errors"],
    )?;
    append_tuple_matrix(
        output,
        "Bootstrap transition and failure matrix",
        &["From", "Input/event", "Success", "Failure/cleanup"],
        &bootstrap["transitions"],
    )?;
    output.push_str(&format!(
        "stdout and stderr are each bounded to {} bytes and every line to {} bytes. Forbidden inputs/behavior: {}.\n",
        bootstrap["stdout_max_bytes"],
        bootstrap["line_max_bytes"],
        bootstrap["forbidden"]
            .as_array()
            .context("forbidden")?
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join(", ")
    ));
    Ok(())
}

fn append_update(output: &mut String, contract: &Value) -> Result<()> {
    let update = contract["update"].as_object().context("update")?;
    output.push_str("\n## Update authority, Ed25519 crypto, and transaction table\n\n| Concern | Exact v1 contract |\n|---|---|\n");
    for (key, value) in update {
        let rendered = value
            .as_str()
            .map(str::to_string)
            .or_else(|| {
                value.as_array().map(|items| {
                    items
                        .iter()
                        .filter_map(Value::as_str)
                        .collect::<Vec<_>>()
                        .join(" -> ")
                })
            })
            .unwrap_or_else(|| value.to_string());
        output.push_str(&format!("| `{key}` | {} |\n", rendered.replace('|', "\\|")));
    }
    output.push_str("\nThe server is sole coordinator. FULL_APP/AUTOMATION may request but never dictate stage source, destination, paths, participants, timing, or commit. Conflicts return `BUSY`. Affected full-app/control attachments owning transferable work gate READY; observers do not.\n");
    Ok(())
}
