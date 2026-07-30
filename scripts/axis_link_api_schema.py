#!/usr/bin/env python3
"""Generate the closed Axis Link companion types for the captured JSON API."""

import argparse
import json
import re
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
API = ROOT / "docs/next/api/axis-api.schema.json"
OUTPUT = ROOT / "proto/axis_link_v1_api.proto"
VALIDATION_OUTPUT = ROOT / "proto/axis_link_v1_validation.json"
CONTRACT = ROOT / "proto/axis_link_v1_contract.json"
RUST_OUTPUT = ROOT / "src/protocol/axis_link_v1/operation_api_contract.rs"

DEDICATED_OPERATIONS = {
    "agent.explain",
    "pane.edges",
    "pane.focus_direction",
    "pane.layout",
    "pane.neighbor",
    "pane.resize",
    "workspace.candidates",
    "workspace.resources",
    "worktree.list",
}
DEDICATED_RESULTS = {
    "agent_explain",
    "pane_edges",
    "pane_focus_direction",
    "pane_layout",
    "pane_neighbor",
    "pane_resize",
    "workspace_candidates",
    "worktree_list",
}

MESSAGE_FIELD_NUMBERS = {
    "ApiRequestBrowserOpenParams": {"pane_id": 2, "url": 3},
}


def reserved_lines(numbers: list[int], indent: str = "  ") -> list[str]:
    if not numbers:
        return []
    ranges: list[tuple[int, int]] = []
    start = end = numbers[0]
    for number in numbers[1:]:
        if number == end + 1:
            end = number
        else:
            ranges.append((start, end))
            start = end = number
    ranges.append((start, end))
    return [
        f"{indent}reserved {start};" if start == end else f"{indent}reserved {start} to {end};"
        for start, end in ranges
    ]


def camel(value: str) -> str:
    return "".join(part[:1].upper() + part[1:] for part in re.split(r"[^A-Za-z0-9]+", value) if part)


def snake(value: str) -> str:
    value = re.sub(r"([a-z0-9])([A-Z])", r"\1_\2", value)
    return re.sub(r"[^A-Za-z0-9]+", "_", value).strip("_").lower()


def rust_ident(value: str) -> str:
    value = snake(value)
    return f"r#{value}" if value in {"match", "type"} else value


class Proto:
    def __init__(self, prefix: str, definitions: dict[str, object]):
        self.prefix = prefix
        self.definitions = definitions
        self.extra: list[str] = []

    def name(self, value: str) -> str:
        return f"{self.prefix}{value}"

    def ref_name(self, schema: dict[str, object]) -> str:
        return self.name(str(schema["$ref"]).rsplit("/", 1)[-1])

    def nullable(self, schema: object) -> tuple[object, bool]:
        if isinstance(schema, dict) and "anyOf" in schema:
            choices = [item for item in schema["anyOf"] if item.get("type") != "null"]
            if len(choices) == 1 and len(choices) != len(schema["anyOf"]):
                return choices[0], True
        if isinstance(schema, dict) and isinstance(schema.get("type"), list):
            types = [item for item in schema["type"] if item != "null"]
            if len(types) == 1 and len(types) != len(schema["type"]):
                copy = dict(schema)
                copy["type"] = types[0]
                return copy, True
        return schema, False

    def field_type(self, owner: str, field: str, schema: object) -> tuple[str, str]:
        schema, nullable = self.nullable(schema)
        if schema is True:
            raise ValueError(f"untyped field forbidden: {owner}.{field}")
        assert isinstance(schema, dict), (owner, field, schema)
        optional = "optional " if nullable else ""
        if "$ref" in schema:
            return optional, self.ref_name(schema)
        if "enum" in schema:
            enum_name = f"{owner}{camel(field)}"
            self.extra.append(self.enum(enum_name, schema["enum"]))
            return optional, enum_name
        kind = schema.get("type")
        if kind == "array":
            _, item = self.field_type(owner + camel(field), "item", schema["items"])
            return "repeated ", item
        if kind == "object" and isinstance(schema.get("additionalProperties"), dict):
            _, value = self.field_type(owner + camel(field), "value", schema["additionalProperties"])
            return "", f"map<string, {value}>"
        if kind == "object":
            nested = f"{owner}{camel(field)}"
            self.extra.append(self.message(nested, schema))
            return optional, nested
        if kind == "string":
            return optional, "string"
        if kind == "boolean":
            return optional, "bool"
        if kind == "number":
            return optional, "double"
        if kind == "integer":
            fmt = schema.get("format")
            if fmt in {"uint", "uint8", "uint16", "uint32"}:
                return optional, "uint32"
            if fmt in {"uint64", "usize"}:
                return optional, "uint64"
            if fmt in {"int", "int8", "int16", "int32"}:
                return optional, "int32"
            return optional, "int64"
        raise ValueError(f"unsupported schema for {owner}.{field}: {schema}")

    def enum(self, name: str, values: list[str]) -> str:
        prefix = snake(name).upper()
        lines = [f"enum {name} {{", f"  {prefix}_UNSPECIFIED = 0;"]
        for number, value in enumerate(values, 1):
            symbol = re.sub(r"[^A-Za-z0-9]+", "_", str(value)).strip("_").upper() or "EMPTY"
            lines.append(f"  {prefix}_{symbol} = {number};")
        lines.append(f"  reserved {len(values) + 1} to 255;")
        lines.append("}")
        return "\n".join(lines)

    def union(self, name: str, schema: dict[str, object]) -> str:
        variants = schema["oneOf"]
        lines = [f"message {name} {{", "  oneof value {"]
        messages = []
        for number, variant in enumerate(variants, 1):
            constants = [
                (key, value["const"])
                for key, value in variant.get("properties", {}).items()
                if isinstance(value, dict) and "const" in value
            ]
            if len(constants) != 1:
                raise ValueError(f"{name} union lacks one discriminator: {constants}")
            discriminator, tag = constants[0]
            variant_name = f"{name}{camel(str(tag))}"
            field_name = snake(str(tag))
            lines.append(f"    {variant_name} {field_name} = {number};")
            body = dict(variant)
            body["properties"] = {
                key: value for key, value in variant.get("properties", {}).items() if key != discriminator
            }
            body["required"] = [key for key in variant.get("required", []) if key != discriminator]
            messages.append(self.message(variant_name, body))
        lines.extend(["  }", f"  reserved {len(variants) + 1} to 255;", "}"])
        return "\n\n".join(["\n".join(lines), *messages])

    def message(self, name: str, schema: dict[str, object]) -> str:
        if "oneOf" in schema:
            return self.union(name, schema)
        required = set(schema.get("required", []))
        properties = schema.get("properties", {})
        lines = [f"message {name} {{"]
        field_numbers = MESSAGE_FIELD_NUMBERS.get(name)
        number = 1
        used_numbers = set()
        for field, field_schema in properties.items():
            if isinstance(field_schema, dict) and "const" in field_schema:
                continue
            qualifier, kind = self.field_type(name, field, field_schema)
            if qualifier == "" and not kind.startswith("map<"):
                qualifier = "optional "
            field_number = field_numbers[field] if field_numbers is not None else number
            lines.append(f"  {qualifier}{kind} {snake(field)} = {field_number};")
            used_numbers.add(field_number)
            number += 1
        if field_numbers is None:
            lines.append(f"  reserved {number} to 255;")
        else:
            lines.extend(reserved_lines([value for value in range(1, 256) if value not in used_numbers]))
        lines.append("}")
        return "\n".join(lines)

    def definitions_proto(self, exclude: set[str] = frozenset()) -> str:
        chunks = []
        for name, schema in self.definitions.items():
            if name in exclude:
                continue
            if "enum" in schema:
                chunks.append(self.enum(self.name(name), schema["enum"]))
            else:
                chunks.append(self.message(self.name(name), schema))
        chunks.extend(self.extra)
        return "\n\n".join(chunks)


def operation_arguments(request: dict[str, object]) -> tuple[str, dict[str, str]]:
    lines = ["message ApiOperationArguments {", "  oneof value {"]
    mapping = {}
    omitted = []
    for number, variant in enumerate(request["oneOf"], 1):
        properties = variant["properties"]
        method = properties["method"]["const"]
        if method in DEDICATED_OPERATIONS:
            omitted.append(number)
            continue
        params = properties["params"]["$ref"].rsplit("/", 1)[-1]
        field = snake(method)
        lines.append(f"    ApiRequest{params} {field} = {number};")
        mapping["OPERATION_" + method.replace(".", "_").upper()] = field
    lines.append("  }")
    lines.append("  optional ApiOperationAuthority authority = 200;")
    lines.extend(reserved_lines(omitted))
    lines.append(f"  reserved {len(request['oneOf']) + 1} to 199;")
    lines.extend([
        "  reserved 201 to 255;",
        "}",
        "",
        "message ApiOperationAuthority {",
        "  optional string workspace_id = 1;",
        "  optional string tab_id = 2;",
        "  optional string pane_id = 3;",
        "  optional uint64 ownership_generation = 4;",
        "  optional bytes target_attachment_id = 5;",
        "  reserved 6 to 15;",
        "}",
    ])
    return "\n".join(lines), mapping


def operation_results(response: dict[str, object], builder: Proto) -> tuple[str, dict[str, str]]:
    lines = ["message ApiOperationResult {", "  oneof value {"]
    messages = []
    mapping = {}
    omitted = []
    variants = response["oneOf"]
    for number, variant in enumerate(variants, 1):
        tag = variant["properties"]["type"]["const"]
        if tag in DEDICATED_RESULTS:
            omitted.append(number)
            continue
        field = snake(tag)
        kind = f"ApiResultResponse{camel(tag)}"
        body = dict(variant)
        body["properties"] = {key: value for key, value in variant["properties"].items() if key != "type"}
        body["required"] = [key for key in variant.get("required", []) if key != "type"]
        messages.append(builder.message(kind, body))
        lines.append(f"    {kind} {field} = {number};")
        mapping["RESULT_" + tag.upper()] = field
    lines.append("  }")
    lines.extend(reserved_lines(omitted))
    lines.extend([f"  reserved {len(variants) + 1} to 255;", "}"])
    return "\n\n".join(["\n".join(lines), *messages]), mapping


def validation_annotations(request: dict[str, object]) -> str:
    parameter_names = {
        variant["properties"]["params"]["$ref"].rsplit("/", 1)[-1]
        for variant in request["oneOf"]
    }
    required = {
        f".axis.link.v1.ApiRequest{name}": [snake(field) for field in schema.get("required", [])]
        for name, schema in request["$defs"].items()
        if name in parameter_names and schema.get("required")
    }
    nested = {
        f".axis.link.v1.ApiRequest{name}": [snake(field) for field in schema.get("required", [])]
        for name, schema in request["$defs"].items()
        if name not in parameter_names and schema.get("required")
    }
    return json.dumps(
        {
            "version": 1,
            "required_message_count": len(required),
            "required_fields": required,
            "nested_required_fields": nested,
        },
        indent=2,
        sort_keys=True,
    ) + "\n"


class RustValidator:
    def __init__(self, definitions: dict[str, object]):
        self.definitions = definitions
        self.helpers: dict[str, str] = {}

    @staticmethod
    def nullable(schema: object) -> object:
        if isinstance(schema, dict) and "anyOf" in schema:
            choices = [item for item in schema["anyOf"] if item.get("type") != "null"]
            if len(choices) == 1 and len(choices) != len(schema["anyOf"]):
                return choices[0]
        if isinstance(schema, dict) and isinstance(schema.get("type"), list):
            types = [item for item in schema["type"] if item != "null"]
            if len(types) == 1 and len(types) != len(schema["type"]):
                copy = dict(schema)
                copy["type"] = types[0]
                return copy
        return schema

    def predicate(self, owner: str, field: str, schema: object, value: str) -> str:
        schema = self.nullable(schema)
        if schema is True:
            raise ValueError(f"untyped field forbidden: {owner}.{field}")
        assert isinstance(schema, dict), (owner, field, schema)
        if "$ref" in schema:
            target = str(schema["$ref"]).rsplit("/", 1)[-1]
            target_schema = self.definitions[target]
            if "enum" in target_schema:
                enum_name = f"ApiRequest{target}"
                return f"generated::{enum_name}::try_from(*{value}).is_ok_and(|value| value as i32 != 0)"
            self.ensure_helper(f"ApiRequest{target}", target_schema)
            return f"validate_{snake('ApiRequest' + target)}({value})"
        if "enum" in schema:
            enum_name = f"{owner}{camel(field)}"
            return f"generated::{enum_name}::try_from(*{value}).is_ok_and(|value| value as i32 != 0)"
        kind = schema.get("type")
        if kind == "string":
            limit = 16_384 if field == "url" else int(schema.get("maxLength", 4_096))
            base = f"!{value}.is_empty() && {value}.len() <= {limit}"
            return f"{base} && valid_api_url({value})" if field == "url" else base
        if kind == "boolean":
            return "true"
        if kind in {"integer", "number"}:
            checks = [f"{value}.is_finite()"] if kind == "number" else []
            unsigned = str(schema.get("format", "")).startswith("uint") or schema.get("format") == "usize"
            if "minimum" in schema and not (unsigned and schema["minimum"] <= 0):
                checks.append(f"*{value} >= {schema['minimum']}")
            if "maximum" in schema:
                checks.append(f"*{value} <= {schema['maximum']}")
            if schema.get("format") == "usize":
                checks.append(f"*{value} <= u32::MAX as u64")
            return " && ".join(checks) or "true"
        if kind == "object":
            nested = f"{owner}{camel(field)}"
            self.ensure_helper(nested, schema)
            return f"validate_{snake(nested)}({value})"
        raise ValueError(f"unsupported validation schema for {owner}.{field}: {schema}")

    @staticmethod
    def callback(predicate: str, argument: str, allow_direct: bool = True) -> str:
        direct = re.fullmatch(r"(validate_[a-z0-9_]+)\(item\)", predicate)
        return direct.group(1) if allow_direct and argument == "item" and direct else f"|{argument}| {predicate}"

    def field_check(self, owner: str, field: str, schema: object, required: bool) -> str:
        schema = self.nullable(schema)
        assert isinstance(schema, dict), (owner, field, schema)
        rust_field = rust_ident(field)
        kind = schema.get("type")
        if kind == "array":
            item = self.predicate(owner + camel(field), "item", schema["items"], "item")
            present = f"!value.{rust_field}.is_empty() && " if required else ""
            argument = "_" if item == "true" else "item"
            callback = self.callback(item, argument)
            return f"{present}value.{rust_field}.len() <= 64 && value.{rust_field}.iter().all({callback})"
        if kind == "object" and isinstance(schema.get("additionalProperties"), dict):
            item = self.predicate(owner + camel(field), "value", schema["additionalProperties"], "item")
            present = f"!value.{rust_field}.is_empty() && " if required else ""
            item_name = "_" if item == "true" else "item"
            return (
                f"{present}value.{rust_field}.len() <= 64 && value.{rust_field}.iter().all(|(key, {item_name})| "
                f"!key.is_empty() && key.len() <= 4096 && {item})"
            )
        predicate = self.predicate(owner, field, schema, "item")
        option = "is_some_and" if required else "is_none_or"
        argument = "_" if predicate == "true" else "item"
        recursive_box = owner == "ApiRequestLayoutNodeSplit" and field in {"first", "second"}
        return f"value.{rust_field}.as_ref().{option}({self.callback(predicate, argument, not recursive_box)})"

    def ensure_helper(self, name: str, schema: dict[str, object]) -> None:
        if name in self.helpers:
            return
        self.helpers[name] = ""
        if "oneOf" in schema:
            module = snake(name)
            arms = []
            for variant in schema["oneOf"]:
                constants = [
                    (key, value["const"])
                    for key, value in variant.get("properties", {}).items()
                    if isinstance(value, dict) and "const" in value
                ]
                if len(constants) != 1:
                    raise ValueError(f"{name} union lacks one discriminator")
                discriminator, tag = constants[0]
                variant_name = f"{name}{camel(str(tag))}"
                body = dict(variant)
                body["properties"] = {
                    key: value for key, value in variant.get("properties", {}).items() if key != discriminator
                }
                body["required"] = [key for key in variant.get("required", []) if key != discriminator]
                self.ensure_helper(variant_name, body)
                arms.append(
                    f"generated::{module}::Value::{camel(str(tag))}(item) => "
                    f"validate_{snake(variant_name)}(item)"
                )
            body = ",\n            ".join(arms)
            self.helpers[name] = (
                f"fn validate_{snake(name)}(value: &generated::{name}) -> bool {{\n"
                f"    value.value.as_ref().is_some_and(|value| match value {{\n"
                f"            {body},\n"
                f"        }})\n"
                f"}}"
            )
            return
        required = set(schema.get("required", []))
        checks = [
            self.field_check(name, field, field_schema, field in required)
            for field, field_schema in schema.get("properties", {}).items()
            if not (isinstance(field_schema, dict) and "const" in field_schema)
        ]
        expression = "\n        && ".join(checks) or "true"
        parameter = "value" if checks else "_value"
        self.helpers[name] = (
            f"fn validate_{snake(name)}({parameter}: &generated::{name}) -> bool {{\n"
            f"    {expression}\n"
            f"}}"
        )

    def operation_function(self, request: dict[str, object]) -> str:
        arms = []
        for variant in request["oneOf"]:
            properties = variant["properties"]
            method = properties["method"]["const"]
            if method in DEDICATED_OPERATIONS:
                continue
            params = properties["params"]["$ref"].rsplit("/", 1)[-1]
            name = f"ApiRequest{params}"
            self.ensure_helper(name, self.definitions[params])
            arms.append(
                f"        (OperationCode::Operation{camel(method.replace('.', '_'))}, "
                f"Some(Value::{camel(snake(method))}(value))) => validate_{snake(name)}(value),"
            )
        return "\n".join([
            "pub fn api_arguments_semantically_valid(operation: OperationCode, arguments: &generated::ApiOperationArguments) -> bool {",
            "    use generated::api_operation_arguments::Value;",
            "    match (operation, arguments.value.as_ref()) {",
            *arms,
            "        _ => false,",
            "    }",
            "}",
        ])

    def render(self, request: dict[str, object]) -> str:
        operation = self.operation_function(request)
        helpers = "\n\n".join(self.helpers[name] for name in sorted(self.helpers))
        url = """fn valid_api_url(value: &str) -> bool {
    if value.len() > 16_384 || value.bytes().any(|byte| byte.is_ascii_control()) {
        return false;
    }
    let (scheme, rest) = if let Some(rest) = value.strip_prefix("https://") {
        ("https", rest)
    } else if let Some(rest) = value.strip_prefix("http://") {
        ("http", rest)
    } else {
        return false;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    if authority.is_empty() || authority.contains('@') {
        return false;
    }
    if scheme == "https" {
        return true;
    }
    let host = authority
        .strip_prefix('[')
        .and_then(|value| value.split_once(']').map(|(host, _)| host))
        .unwrap_or_else(|| authority.split(':').next().unwrap_or_default());
    host.eq_ignore_ascii_case("localhost")
        || host == "::1"
        || host.parse::<std::net::Ipv4Addr>().is_ok_and(|address| address.is_loopback())
}"""
        return "\n\n".join([operation, helpers, url])


def generate() -> str:
    schema = json.loads(API.read_text())["schemas"]
    request = schema["request"]
    response = schema["success_response"]
    request_builder = Proto("ApiRequest", request["$defs"])
    response_builder = Proto("ApiResult", response["$defs"])
    args, _ = operation_arguments(request)
    results, _ = operation_results(response["$defs"]["ResponseResult"], response_builder)
    return "\n\n".join(
        [
            'syntax = "proto3";\n\npackage axis.link.v1;\n\n// Generated from docs/next/api/axis-api.schema.json. Do not edit by hand.',
            args,
            results,
            request_builder.definitions_proto(),
            response_builder.definitions_proto({"ResponseResult"}),
        ]
    ) + "\n"


def generate_rust() -> str:
    schema = json.loads(API.read_text())["schemas"]
    rows = [row for row in json.loads(CONTRACT.read_text())["operations"] if row["arguments"] == "api"]
    lines = [
        "// Derived from proto/axis_link_v1_contract.json; do not edit by hand.",
        "pub const fn api_operation_argument_fields(operation: OperationCode) -> Option<&'static [&'static str]> {",
        "    Some(match operation {",
    ]
    for row in rows:
        fields = ", ".join(f'\"{field}\"' for field in row["argument_fields"])
        lines.append(f"        OperationCode::Operation{camel(row['name'].removeprefix('OPERATION_').lower())} => &[{fields}],")
    lines += ["        _ => return None,", "    })", "}", "", "pub const fn api_operation_required_fields(operation: OperationCode) -> Option<&'static [&'static str]> {", "    Some(match operation {"]
    for row in rows:
        required = [row["argument_fields"][0], *[field for field in row["argument_fields"] if field.startswith("api.authority.")]]
        fields = ", ".join(f'\"{field}\"' for field in required)
        lines.append(f"        OperationCode::Operation{camel(row['name'].removeprefix('OPERATION_').lower())} => &[{fields}],")
    lines += ["        _ => return None,", "    })", "}", "", "pub fn default_api_arguments(operation: OperationCode) -> generated::ApiOperationArguments {", "    use generated::api_operation_arguments::Value;", "    generated::ApiOperationArguments {", "        value: Some(match operation {"]
    for row in rows:
        variant = row["schema_audit"]["api_argument_variant"]
        lines.append(f"            OperationCode::Operation{camel(row['name'].removeprefix('OPERATION_').lower())} => Value::{camel(variant)}(Default::default()),")
    lines += ["            _ => unreachable!(\"operation does not use ApiOperationArguments\"),", "        }),", "        authority: None,", "    }", "}", "", "pub fn default_api_result(operation: OperationCode) -> generated::ApiOperationResult {", "    use generated::api_operation_result::Value;", "    generated::ApiOperationResult {", "        value: Some(match operation {"]
    for row in rows:
        variant = row["schema_audit"]["api_result_variant"]
        lines.append(f"            OperationCode::Operation{camel(row['name'].removeprefix('OPERATION_').lower())} => Value::{camel(variant)}(Default::default()),")
    lines += ["            _ => unreachable!(\"operation does not use ApiOperationResult\"),", "        }),", "    }", "}", "", "pub fn api_argument_fields(arguments: &generated::ApiOperationArguments) -> Vec<&'static str> {", "    use generated::api_operation_arguments::Value;", "    let mut fields = Vec::new();", "    if let Some(value) = arguments.value.as_ref() {", "        fields.push(match value {"]
    for row in rows:
        variant = row["schema_audit"]["api_argument_variant"]
        lines.append(f"            Value::{camel(variant)}(_) => \"api.{variant}\",")
    lines += ["        });", "    }", "    if let Some(authority) = arguments.authority.as_ref() {", "        if authority.workspace_id.is_some() { fields.push(\"api.authority.workspace_id\"); }", "        if authority.tab_id.is_some() { fields.push(\"api.authority.tab_id\"); }", "        if authority.pane_id.is_some() { fields.push(\"api.authority.pane_id\"); }", "        if authority.ownership_generation.is_some() { fields.push(\"api.authority.ownership_generation\"); }", "        if authority.target_attachment_id.is_some() { fields.push(\"api.authority.target_attachment_id\"); }", "    }", "    fields", "}", "", "pub fn api_arguments_match_operation(operation: OperationCode, arguments: &generated::ApiOperationArguments) -> bool {", "    use generated::api_operation_arguments::Value;", "    matches!((operation, arguments.value.as_ref()),"]
    for index, row in enumerate(rows):
        prefix = "        " if index == 0 else "        | "
        variant = row["schema_audit"]["api_argument_variant"]
        lines.append(f"{prefix}(OperationCode::Operation{camel(row['name'].removeprefix('OPERATION_').lower())}, Some(Value::{camel(variant)}(_)))")
    lines += ["    )", "}", "", "pub fn api_result_matches_operation(operation: OperationCode, result: &generated::ApiOperationResult) -> bool {", "    use generated::api_operation_result::Value;", "    matches!((operation, result.value.as_ref()),"]
    for index, row in enumerate(rows):
        prefix = "        " if index == 0 else "        | "
        variant = row["schema_audit"]["api_result_variant"]
        lines.append(f"{prefix}(OperationCode::Operation{camel(row['name'].removeprefix('OPERATION_').lower())}, Some(Value::{camel(variant)}(_)))")
    lines += ["    )", "}", ""]
    lines.append(RustValidator(schema["request"]["$defs"]).render(schema["request"]))
    lines.append("")
    return "\n".join(lines)


def normalize_text(value: str) -> str:
    return "\n".join(line.rstrip() for line in value.splitlines()) + "\n"


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--check", action="store_true")
    parser.add_argument("--out-root", type=Path, default=ROOT)
    args = parser.parse_args()
    generated = generate()
    generated_rust = generate_rust()
    request = json.loads(API.read_text())["schemas"]["request"]
    generated_validation = validation_annotations(request)
    outputs = {
        args.out_root / OUTPUT.relative_to(ROOT): normalize_text(generated),
        args.out_root / RUST_OUTPUT.relative_to(ROOT): normalize_text(generated_rust),
        args.out_root / VALIDATION_OUTPUT.relative_to(ROOT): normalize_text(generated_validation),
    }
    if args.check:
        stale = [str(path.relative_to(args.out_root)) for path, value in outputs.items() if not path.exists() or path.read_text() != value]
        if stale:
            raise SystemExit(f"Axis Link API companion artifacts are stale: {', '.join(stale)}; run scripts/axis_link_api_schema.py")
        print("Axis Link API companion schema is current")
    else:
        for path, value in outputs.items():
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(value)
        print("generated " + ", ".join(str(path.relative_to(args.out_root)) for path in outputs))


if __name__ == "__main__":
    main()
