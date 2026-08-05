import hashlib
import json
import re
import subprocess
import sys
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
PROTO = ROOT / "proto/axis_link_v1.proto"
CONTRACT = ROOT / "proto/axis_link_v1_contract.json"
INVENTORY = ROOT / "docs/next/communication-inventory.json"
MAPPING = ROOT / "docs/next/schema/axis-link-v1-inventory-map.json"
SCHEMA = ROOT / "docs/next/schema/axis-link-v1.schema.json"
AUDIT = ROOT / "docs/next/AXIS_LINK_V1_SCHEMA_AUDIT.md"
API_SCHEMA = ROOT / "docs/next/api/axis-api.schema.json"
API_PROTO = ROOT / "proto/axis_link_v1_api.proto"
HASHES = ROOT / "proto/generated/SHA256SUMS"
VALIDATION = ROOT / "proto/axis_link_v1_validation.json"

LIVE_RESULT_HANDLERS = {
    "OPERATION_AGENT_FOCUS": ("src/app/api/agents.rs", "handle_agent_focus"),
    "OPERATION_AGENT_READ": ("src/app/api/agents.rs", "handle_agent_read"),
    "OPERATION_AGENT_RENAME": ("src/app/api/agents.rs", "handle_agent_rename"),
    "OPERATION_PANE_FOCUS": ("src/app/api/panes.rs", "handle_pane_focus"),
    "OPERATION_PANE_RENAME": ("src/app/api/panes.rs", "handle_pane_rename"),
    "OPERATION_TAB_FOCUS": ("src/app/api/tabs.rs", "handle_tab_focus"),
    "OPERATION_TAB_MOVE": ("src/app/api/tabs.rs", "handle_tab_move"),
    "OPERATION_TAB_RENAME": ("src/app/api/tabs.rs", "handle_tab_rename"),
    "OPERATION_WORKSPACE_EXTEND": ("src/app/api/workspaces.rs", "handle_workspace_extend"),
    "OPERATION_WORKSPACE_FOCUS": ("src/app/api/workspaces.rs", "handle_workspace_focus"),
    "OPERATION_WORKSPACE_MOVE": ("src/app/api/workspaces.rs", "handle_workspace_move"),
    "OPERATION_WORKSPACE_PIN": ("src/app/api/workspaces.rs", "handle_workspace_pin"),
    "OPERATION_WORKSPACE_RENAME": ("src/app/api/workspaces.rs", "handle_workspace_rename"),
    "OPERATION_WORKSPACE_UNPIN": ("src/app/api/workspaces.rs", "handle_workspace_pin"),
}


def rust_function(path, name):
    source = (ROOT / path).read_text()
    match = re.search(rf"\bfn\s+{re.escape(name)}\b", source)
    if not match:
        raise AssertionError(f"missing {path}::{name}")
    start = source.index("{", match.end())
    depth = 1
    end = start + 1
    while depth:
        depth += (source[end] == "{") - (source[end] == "}")
        end += 1
    return source[start + 1:end - 1]


def live_result_variants(path, handler, seen=frozenset()):
    if handler in seen:
        return set()
    body = rust_function(path, handler)
    variants = set(re.findall(r"ResponseResult::(\w+)", body))
    for callee in re.findall(r"self\.(handle_\w+)\s*\(", body):
        variants |= live_result_variants(path, callee, seen | {handler})
    return variants


def upper_camel(value):
    return "".join(part.capitalize() for part in value.split("_"))


class AxisLinkSchemaTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.proto = PROTO.read_text()
        cls.contract = json.loads(CONTRACT.read_text())
        cls.inventory = json.loads(INVENTORY.read_text())
        cls.mapping = json.loads(MAPPING.read_text())
        cls.schema = json.loads(SCHEMA.read_text())
        cls.api_schema = json.loads(API_SCHEMA.read_text())
        cls.audit = AUDIT.read_text()

    def test_inventory_mapping_is_complete_and_closed(self):
        entries = self.inventory["entries"]
        mappings = self.mapping["mappings"]
        self.assertEqual(set(entries), set(mappings))
        self.assertEqual(self.mapping["entry_count"], len(entries))
        self.assertEqual(self.mapping["unmapped_count"], 0)
        self.assertFalse(any(not row["target"] for row in mappings.values()))
        self.assertFalse(any("*" in row["target"] for row in mappings.values()))
        logical = [row for row in mappings.values() if row["kind"] not in {"source_site", "semantic_type"}]
        self.assertTrue(logical)

    def test_every_inventory_operation_is_a_closed_enum_symbol(self):
        symbols = set(re.findall(r"^\s*(OPERATION_[A-Z0-9_]+)\s*=\s*\d+;", self.proto, re.MULTILINE))
        operations = self.contract["operations"]
        self.assertEqual(len(operations), 120)
        self.assertEqual({row["name"] for row in operations}, symbols - {"OPERATION_UNSPECIFIED"})
        capabilities = set(re.findall(r"^\s*(CAPABILITY_[A-Z0-9_]+)\s*=\s*\d+;", self.proto, re.MULTILINE))
        results = set(re.findall(r"^\s*(RESULT_[A-Z0-9_]+)\s*=\s*\d+;", self.proto, re.MULTILINE))
        domains = set(re.findall(r"^\s*(DOMAIN_[A-Z0-9_]+)\s*=\s*\d+;", self.proto, re.MULTILINE))
        argument_fields = set(re.findall(r"^\s*[A-Za-z0-9_]+\s+([a-z_]+)\s*=\s*\d+;", self.proto[self.proto.index("message OperationArguments"):self.proto.index("message EmptyArguments")], re.MULTILINE))
        result_values = set(re.findall(r"^\s*[A-Za-z0-9_]+\s+([a-z_]+)\s*=\s*\d+;", self.proto[self.proto.index("message OperationResult"):self.proto.index("message EmptyResult")], re.MULTILINE))
        error_codes = set(re.findall(r"^\s*(ERROR_CODE_[A-Z0-9_]+)\s*=\s*\d+;", self.proto, re.MULTILINE))
        mapped = {
            row["target"].rsplit(".", 1)[-1]
            for row in self.mapping["mappings"].values()
            if row["target"].startswith("request.operation.OPERATION_")
        }
        self.assertTrue(mapped <= symbols)
        mapped_result_symbols = {
            row["target"].rsplit(".", 1)[-1]
            for row in self.mapping["mappings"].values()
            if row["target"].startswith("response.result.RESULT_")
        }
        self.assertTrue(mapped_result_symbols <= results)
        self.assertTrue(mapped_result_symbols <= {row["result"] for row in operations})
        for operation in operations:
            self.assertIn(operation["capability"], capabilities)
            self.assertIn(operation["arguments"], argument_fields)
            self.assertIn(operation["result"], results)
            self.assertIn(operation["domain"], domains)
            self.assertLessEqual(operation["deadline_ms"], 30_000)
            self.assertTrue(operation["roles"])
            self.assertIn(operation["result_value"], result_values)
            self.assertTrue(set(operation["allowed_errors"]) <= error_codes)
            self.assertIn(operation["handoff"], {"transfer", "complete_or_abort_before_transfer"})
            self.assertIsInstance(operation["argument_fields"], list)
        self.assertEqual({row["result"] for row in operations}, results - {"RESULT_UNSPECIFIED"})
        expected = {
            "OPERATION_SERVER_AGENT_MANIFESTS": "RESULT_AGENT_MANIFEST_STATUS",
            "OPERATION_SERVER_RELOAD_AGENT_MANIFESTS": "RESULT_AGENT_MANIFEST_RELOAD",
            "OPERATION_SERVER_RELOAD_CONFIG": "RESULT_CONFIG_RELOAD",
        }
        by_name = {row["name"]: row for row in operations}
        for operation, result in expected.items():
            self.assertEqual((by_name[operation]["result"], by_name[operation]["result_value"]), (result, "api"))
        mapped_results = {
            key: value["target"].removeprefix("response.result.")
            for key, value in self.mapping["mappings"].items()
            if key in {
                "message:api_result:AgentManifestReload",
                "message:api_result:AgentManifestStatus",
                "message:api_result:ConfigReload",
            }
        }
        self.assertEqual(set(mapped_results.values()), set(expected.values()))

    def test_all_120_operation_schema_audit_rows_track_api_semantics(self):
        operations = self.contract["operations"]
        summary = self.contract["operation_schema_audit"]
        self.assertEqual(len(operations), summary["operation_count"])
        self.assertEqual(summary["legacy_operation_count"], 93)
        dedicated_corrections = {
            "OPERATION_AGENT_EXPLAIN",
            "OPERATION_PANE_EDGES",
            "OPERATION_PANE_FOCUS_DIRECTION",
            "OPERATION_PANE_LAYOUT",
            "OPERATION_PANE_NEIGHBOR",
            "OPERATION_PANE_RESIZE",
            "OPERATION_WORKSPACE_CANDIDATES",
            "OPERATION_WORKSPACE_RESOURCES",
            "OPERATION_WORKTREE_LIST",
        }
        self.assertEqual(set(summary["correction_classes"]["dedicated_link_types"]), dedicated_corrections)
        api = self.api_schema["schemas"]["request"]
        api_rows = {}
        for variant in api["oneOf"]:
            properties = variant["properties"]
            operation = "OPERATION_" + properties["method"]["const"].replace(".", "_").upper()
            params_type = properties["params"]["$ref"].rsplit("/", 1)[-1]
            definition = api["$defs"][params_type]
            api_rows[operation] = (
                properties["method"]["const"],
                params_type,
                sorted(definition.get("properties", {})),
                sorted(definition.get("required", [])),
            )
        self.assertEqual(len(api_rows), 93)
        expected_corrections = set(api_rows)
        self.assertEqual(set(summary["corrected_operations"]), expected_corrections)
        self.assertEqual(
            set(summary["correction_classes"]["generated_closed_api_companion"]),
            expected_corrections - dedicated_corrections,
        )
        for operation in operations:
            audit = operation["schema_audit"]
            self.assertIn(audit["status"], {"PASS", "CORRECTED"})
            self.assertTrue(audit["finding"])
            if operation["name"] in api_rows:
                self.assertEqual(
                    (
                        audit["legacy_method"],
                        audit["legacy_params_type"],
                        audit["legacy_params_fields"],
                        audit["legacy_required_params_fields"],
                    ),
                    api_rows[operation["name"]],
                )
                if operation["name"] not in dedicated_corrections:
                    variant = audit["legacy_method"].replace(".", "_")
                    self.assertEqual(operation["arguments"], "api")
                    self.assertEqual(operation["argument_fields"][0], f"api.{variant}")
                    self.assertTrue(
                        all(field.startswith("api.authority.") for field in operation["argument_fields"][1:])
                    )
                    self.assertEqual(operation["result_value"], "api")
                    self.assertEqual(audit["api_argument_variant"], variant)
                    self.assertEqual(audit["api_result_variant"], operation["result"].removeprefix("RESULT_").lower())
            else:
                self.assertIsNone(audit["legacy_method"])
            self.assertEqual(audit["status"] == "CORRECTED", operation["name"] in expected_corrections)
            self.assertIn(f"| `{operation['name']}` |", self.audit)
        self.assertEqual(len(re.findall(r"^\| [0-9]+ \|", self.audit, re.MULTILINE)), 120)

    def test_corrected_result_mappings_match_live_handlers(self):
        operations = {row["name"]: row for row in self.contract["operations"]}
        self.assertEqual(len(LIVE_RESULT_HANDLERS), 14)
        for operation, (path, handler) in LIVE_RESULT_HANDLERS.items():
            expected = upper_camel(operations[operation]["schema_audit"]["api_result_variant"])
            self.assertEqual(live_result_variants(path, handler), {expected}, operation)

    def test_agent_explain_matches_typed_and_local_result_paths(self):
        body = self.proto[
            self.proto.index("message AgentExplainResult"):
            self.proto.index("message AgentManifestInfo")
        ]
        fields = set(re.findall(r"^\s*(?:optional\s+|repeated\s+)?\w+\s+(\w+)\s*=", body, re.MULTILINE))
        expected = {
            "agent", "state", "manifest_source", "manifest_version", "cached_remote_version",
            "local_override_shadowing_remote", "remote_update_status", "remote_update_error",
            "matched_rule", "visible_idle", "visible_blocker", "visible_working",
            "screen_detection_skipped", "screen_detection_skip_reason", "skip_state_update",
            "skipped_update_reason", "fallback_reason", "warning", "evaluated_rules",
        }
        self.assertEqual(fields, expected)
        source = rust_function("src/detect/manifest.rs", "explain_to_json_value")
        hook_source = rust_function("src/app/api/agents.rs", "handle_agent_explain")
        keys = set(re.findall(r'"([a-z_]+)"\s*:', source + hook_source))
        self.assertTrue(expected <= keys)

    def test_amended_operation_masks_and_typed_results_are_exact(self):
        operations = {row["name"]: row for row in self.contract["operations"]}
        expected = {
            "OPERATION_AGENT_EXPLAIN": ("agent_explain", ["agent_explain.target"], "agent_explain"),
            "OPERATION_PANE_EDGES": ("selector", ["selector.pane_id"], "pane_edges"),
            "OPERATION_PANE_FOCUS_DIRECTION": ("pane_focus_direction", ["pane_focus_direction.target", "pane_focus_direction.target.pane_id", "pane_focus_direction.direction"], "pane_focus_direction"),
            "OPERATION_PANE_LAYOUT": ("selector", ["selector.pane_id"], "pane_layout"),
            "OPERATION_PANE_NEIGHBOR": ("pane_neighbor", ["pane_neighbor.target", "pane_neighbor.target.pane_id", "pane_neighbor.direction"], "pane_neighbor"),
            "OPERATION_PANE_RESIZE": ("pane_directional_resize", ["pane_directional_resize.target", "pane_directional_resize.target.pane_id", "pane_directional_resize.direction", "pane_directional_resize.amount"], "pane_resize"),
            "OPERATION_WORKSPACE_CANDIDATES": ("workspace_candidates", ["workspace_candidates.roots", "workspace_candidates.max_depth", "workspace_candidates.limit"], "workspace_candidates"),
            "OPERATION_WORKSPACE_RESOURCES": ("selector", ["selector.workspace_id"], "workspace_resources"),
            "OPERATION_WORKTREE_LIST": ("worktree_list", ["worktree_list.workspace_id", "worktree_list.cwd"], "worktree_list"),
        }
        for name, shape in expected.items():
            row = operations[name]
            self.assertEqual((row["arguments"], row["argument_fields"], row["result_value"]), shape)
        for declaration in (
            "PaneNeighborArguments pane_neighbor = 24;",
            "PaneFocusDirectionArguments pane_focus_direction = 25;",
            "PaneDirectionalResizeArguments pane_directional_resize = 26;",
            "WorkspaceCandidatesArguments workspace_candidates = 27;",
            "WorktreeListArguments worktree_list = 28;",
            "ApiOperationArguments api = 29;",
            "AgentExplainArguments agent_explain = 64;",
            "AgentExplainResult agent_explain = 30;",
            "PaneLayoutResult pane_layout = 31;",
            "PaneNeighborResult pane_neighbor = 32;",
            "PaneEdgesResult pane_edges = 33;",
            "PaneFocusDirectionResult pane_focus_direction = 34;",
            "PaneResizeResult pane_resize = 35;",
            "WorkspaceCandidatesResult workspace_candidates = 36;",
            "WorkspaceResourcesResult workspace_resources = 37;",
            "WorktreeListResult worktree_list = 38;",
            "ApiOperationResult api = 39;",
            "PaneRectangle outer_rectangle = 8;",
            "uint32 layout_order = 9;",
            "PaneRectangle content_rectangle = 32;",
            "string workspace_id = 11;",
            "uint64 layout_ownership_generation = 12;",
        ):
            self.assertIn(declaration, self.proto)
        self.assertNotIn("reserved 24 to 63;", self.proto)
        self.assertNotIn("reserved 39 to 63;", self.proto)
        self.assertIn("reserved 30 to 63;", self.proto)
        self.assertIn("reserved 19, 40 to 63;", self.proto)
        self.assertIn("reserved 105 to 109;", self.proto)

    def test_api_companion_proto_is_generated_and_closed(self):
        result = subprocess.run(
            [sys.executable, str(ROOT / "scripts/axis_link_api_schema.py"), "--check"],
            check=True,
            text=True,
            capture_output=True,
        )
        self.assertIn("current", result.stdout)
        proto = API_PROTO.read_text()
        self.assertIn("message ApiOperationArguments", proto)
        self.assertIn("message ApiOperationResult", proto)
        self.assertNotIn("google.protobuf.Any", proto)
        self.assertNotIn("google.protobuf.Struct", proto)
        self.assertNotIn("serde_json", proto)
        arguments = proto[proto.index("message ApiOperationArguments"):proto.index("message ApiOperationAuthority")]
        results = proto[proto.index("message ApiOperationResult"):proto.index("message ApiResultResponsePong")]
        request_variants = re.findall(r"^    ApiRequest\w+ [a-z0-9_]+ = \d+;$", arguments, re.MULTILINE)
        result_variants = re.findall(r"^    ApiResultResponse\w+ [a-z0-9_]+ = \d+;$", results, re.MULTILINE)
        self.assertEqual(len(request_variants), 84)
        self.assertEqual(len(result_variants), 53)
        self.assertIn("reserved 36;", results)
        self.assertNotIn("agent_explain", arguments)
        self.assertNotIn("pane_neighbor", arguments)
        operations = self.contract["operations"]
        self.assertEqual(
            {row["schema_audit"]["api_argument_variant"] for row in operations if row["arguments"] == "api"},
            {re.search(r" ([a-z0-9_]+) =", declaration).group(1) for declaration in request_variants},
        )
        self.assertEqual(
            {row["schema_audit"]["api_result_variant"] for row in operations if row["result_value"] == "api"},
            {re.search(r" ([a-z0-9_]+) =", declaration).group(1) for declaration in result_variants},
        )

    def test_nested_required_fields_recursive_bounds_and_maps_are_generated(self):
        validation = json.loads(VALIDATION.read_text())
        nested = validation["nested_required_fields"]
        self.assertEqual(
            nested[".axis.link.v1.ApiRequestWorkspaceWorktreeInfo"],
            ["repo_key", "repo_name", "repo_root", "checkout_path", "is_linked_worktree"],
        )
        validator = (ROOT / "src/protocol/axis_link_v1/operation_api_contract.rs").read_text()
        self.assertIn("value.worktree.as_ref().is_none_or(validate_api_request_workspace_worktree_info)", validator)
        self.assertIn("value.env.len() <= 64", validator)
        defs = self.schema["$defs"]
        self.assertEqual(
            defs["axis.link.v1.ApiRequestAgentStartParams"]["properties"]["env"],
            {
                "type": "object",
                "maxProperties": 64,
                "additionalProperties": {
                    "type": "string",
                    "maxLength": 4096,
                    "x-axis-maxBytes": 4096,
                },
            },
        )
        for name, definition in defs.items():
            if not name.startswith(("axis.link.v1.ApiRequest", "axis.link.v1.ApiResult")):
                continue
            for field in definition.get("properties", {}).values():
                if field.get("type") == "array":
                    self.assertEqual(field.get("maxItems"), 64, name)
                if field.get("type") == "object" and "additionalProperties" in field:
                    self.assertEqual(field.get("maxProperties"), 64, name)
        required = (ROOT / "src/protocol/axis_link_v1/operation_required.rs").read_text()
        for field in (
            "pane_neighbor.target.pane_id",
            "pane_focus_direction.target.pane_id",
            "pane_directional_resize.target.pane_id",
        ):
            self.assertIn(field, required)

    def test_compatibility_baseline_and_newer_fixture_are_legal(self):
        prior = ROOT / "proto/fixtures/axis_link_v1_prior_descriptor.bin"
        newer = (ROOT / "proto/fixtures/axis_link_v1_newer.proto").read_text()
        self.assertGreater(prior.stat().st_size, 1000)
        self.assertIn("FutureControl future_control = 200;", newer)
        self.assertIn("PRIORITY_FUTURE = 32;", newer)
        self.assertIn("FutureArguments future = 65;", newer)
        self.assertIn("OPERATION_FUTURE = 256;", newer)

        # Pre-correction wire payloads omit the additive fields and remain valid.
        from scripts.axis_link_external_consumer import fields
        old_offer = b"\x0a\x03obj\x12\x0atext/plain\x18\x03\x22\x20" + bytes(32)
        self.assertEqual(set(fields(old_offer)), {1, 2, 3, 4})
        old_result = b"\x08\x01\x12\x00"
        self.assertEqual(fields(old_result), {1: [1], 2: [b""]})

    def test_clipboard_inline_text_schema_is_exact_and_bounded(self):
        offer = self.schema["$defs"]["axis.link.v1.ClipboardOffer"]
        self.assertEqual(set(offer["properties"]), {"objectId", "mediaType", "declaredSize", "sha256", "text"})
        self.assertEqual(
            offer["properties"]["text"],
            {"type": "string", "maxLength": 4096, "x-axis-maxBytes": 4096},
        )
        result = self.schema["$defs"]["axis.link.v1.ClientEffectResult"]
        self.assertEqual(set(result["properties"]), {"requestId", "success", "error", "clipboardOffer"})
        self.assertEqual(result["properties"]["clipboardOffer"], {"$ref": "#/$defs/axis.link.v1.ClipboardOffer"})
        offer_proto = self.proto[self.proto.index("message ClipboardOffer {"):self.proto.index("message PortOperation {")]
        result_proto = self.proto[self.proto.index("message ClientEffectResult {"):self.proto.index("message WindowTitle {")]
        self.assertIn("optional string text = 16;", offer_proto)
        self.assertIn("reserved 5 to 15;", offer_proto)
        self.assertIn("ClipboardOffer clipboard_offer = 16;", result_proto)
        self.assertIn("reserved 4 to 15;", result_proto)
        self.assertEqual(self.contract["field_defaults"]["string_max_bytes"], 4096)

    def test_invalid_argument_and_handoff_authority_are_exact(self):
        matrix = {row["failure"]: row for row in self.contract["validation_failures"]}
        self.assertEqual(
            matrix["invalid request arguments"],
            {"failure": "invalid request arguments", "outcome": "RESPONSE", "code": "ERROR_CODE_INVALID_ARGUMENT", "detail": "remain connected"},
        )
        server_schema = self.api_schema["schemas"]["request"]["$defs"]["ServerLiveHandoffParams"]
        self.assertEqual(set(server_schema["properties"]), {"expected_protocol", "expected_version"})
        authority = self.schema["$defs"]["axis.link.v1.ApiOperationAuthority"]["properties"]["targetAttachmentId"]
        self.assertEqual((authority["x-axis-minBytes"], authority["x-axis-maxBytes"]), (16, 16))
        self.assertIn("exact_nonzero_id(id, 16)", (ROOT / "src/protocol/axis_link_v1/operation.rs").read_text())

    def test_failure_matrix_has_exact_fatality_classes(self):
        matrix = {row["failure"]: row for row in self.contract["validation_failures"]}
        required = {
            "zero frame length": "CLOSE",
            "prefix above 1 MiB": "CLOSE_NO_DRAIN",
            "truncated frame EOF": "CLOSE",
            "malformed Protobuf": "CLOSE",
            "missing envelope body": "CLOSE",
            "invalid identifier length": "CLOSE",
            "wrong server or attachment ID": "CLOSE",
            "zero/replayed/nonmonotonic message_id": "CLOSE",
            "pre-handshake non-ClientHello": "CLOSE",
            "initial protocol range excludes major 1 or compatible minor": "CLOSE",
            "transport principal authentication failure": "CLOSE",
            "unknown/unspecified role or capability in ClientHello": "CLOSE",
            "requested role not admitted for authenticated principal/carrier": "CLOSE",
            "post-handshake duplicate ClientHello": "CLOSE",
            "major/minor change after handshake": "CLOSE",
            "known envelope body from prohibited endpoint direction": "CLOSE",
            "domain/payload mismatch": "CLOSE",
            "unknown decoded Request operation": "RESPONSE",
            "unauthorized decoded Request": "RESPONSE",
            "Request while attachment PROVISIONAL": "RESPONSE",
            "Request while attachment DRAINING": "RESPONSE",
            "reconnect nonce rejected": "RECONNECT_REJECT_CLOSE",
            "reconnect nonce expired": "RECONNECT_REJECT_CLOSE",
            "invalid request arguments": "RESPONSE",
            "StreamOpen reuses known stream_id": "STREAM_ABORT",
            "StreamAccept outside OPENING including duplicate": "STREAM_ABORT",
            "StreamData outside legal sender direction/open state": "STREAM_ABORT",
            "StreamCredit outside legal receiver direction/nonterminal state": "STREAM_ABORT",
            "StreamHalfClose outside legal direction/state": "STREAM_ABORT",
            "StreamFinish outside legal blob purpose/sender direction/state": "STREAM_ABORT",
            "StreamComplete outside FINISHING or from nonreceiver": "STREAM_ABORT",
            "non-Open stream body for unknown stream_id": "STREAM_ABORT",
            "stream body after COMPLETE or ABORTED tombstone": "IGNORE_AUDIT",
            "stream offset/credit/hash/length error": "STREAM_ABORT",
            "stream arithmetic overflow": "CLOSE",
            "control reserve exhausted": "HARD_CLOSE",
        }
        self.assertEqual({name: matrix[name]["outcome"] for name in required}, required)
        error_codes = set(re.findall(r"^\s*(ERROR_CODE_[A-Z0-9_]+)\s*=\s*\d+;", self.proto, re.MULTILINE))
        self.assertTrue({row["code"] for row in matrix.values()} <= error_codes)
        envelope = self.proto[self.proto.index("oneof body {"):self.proto.index("  reserved 81 to 199;")]
        bodies = set(re.findall(r"^\s+\w+\s+(\w+)\s*=\s*\d+;", envelope, re.MULTILINE))
        directions = self.contract["body_direction_matrix"]
        self.assertEqual(len(directions), 44)
        self.assertEqual({row[0] for row in directions}, bodies)
        self.assertTrue(all(row[3] for row in directions))

    def test_role_domain_stream_matrix_is_default_deny(self):
        roles = self.contract["roles"]
        self.assertEqual(set(roles), {"ROLE_FULL_APP", "ROLE_TERMINAL_CONTROL", "ROLE_TERMINAL_OBSERVE", "ROLE_AUTOMATION"})
        self.assertIn("CAPABILITY_BROWSER_OPEN", roles["ROLE_FULL_APP"])
        self.assertIn("CAPABILITY_BROWSER_OPEN", roles["ROLE_AUTOMATION"])
        browser = next(
            operation
            for operation in self.contract["operations"]
            if operation["name"] == "OPERATION_BROWSER_OPEN"
        )
        self.assertEqual(set(browser["roles"]), {"ROLE_FULL_APP", "ROLE_AUTOMATION"})
        self.assertNotIn("CAPABILITY_CLIPBOARD_WRITE_TEXT", roles["ROLE_AUTOMATION"])
        self.assertNotIn("CAPABILITY_PORT_MAP_LOOPBACK", roles["ROLE_AUTOMATION"])
        self.assertEqual(
            roles["ROLE_TERMINAL_OBSERVE"],
            ["CAPABILITY_TERMINAL_READ", "CAPABILITY_STATE_SUBSCRIBE"],
        )
        self.assertEqual(
            self.contract["domain_grants"]["ROLE_TERMINAL_OBSERVE"],
            ["DOMAIN_SESSION", "DOMAIN_PANES", "DOMAIN_TERMINALS"],
        )
        self.assertNotIn("graphics_blob", self.contract["stream_grants"]["ROLE_AUTOMATION"])
        domains = self.contract["domain_grants"]
        for operation in self.contract["operations"]:
            granted_roles = [role for role, caps in roles.items() if operation["capability"] in caps]
            self.assertTrue(granted_roles, operation["name"])
            self.assertTrue(set(operation["roles"]) <= set(granted_roles))
            for role in operation["roles"]:
                self.assertIn(operation["capability"], roles[role], (operation["name"], role))
                self.assertIn(operation["domain"], domains[role], (operation["name"], role))
            for role in roles:
                allowed = (
                    role in operation["roles"]
                    and operation["capability"] in roles[role]
                    and operation["domain"] in domains[role]
                )
                self.assertEqual(allowed, role in operation["roles"], (operation["name"], role))
        client_effect_names = {
            "BrowserOpen",
            "ClientWindowTitleClear",
            "ClientWindowTitleSet",
            "NotificationShow",
        }
        client_effects = {
            op["inventory_item"]: op
            for op in self.contract["operations"]
            if op["inventory_item"] in client_effect_names
        }
        self.assertEqual(set(client_effects), client_effect_names)
        self.assertTrue(
            all(
                operation["roles"] == ["ROLE_FULL_APP", "ROLE_AUTOMATION"]
                and operation["commit_point"]
                == "before authorized foreground-owner client effect"
                for operation in client_effects.values()
            )
        )

    def test_all_variable_fields_and_aggregate_bounds_are_explicit(self):
        defaults = self.contract["field_defaults"]
        self.assertEqual(defaults, {"string_max_bytes": 4096, "bytes_max_bytes": 1048576, "repeated_max_items": 64})
        limits = {row["name"]: row["value"] for row in self.contract["system_limits"]}
        required = {
            "clients_per_server": 32,
            "requests_per_attachment": 128,
            "streams_per_attachment": 64,
            "ports_per_attachment": 128,
            "subscriptions_per_attachment": 64,
            "reliable_queue_messages": 256,
            "reliable_queue_bytes": 2 * 1024 * 1024,
            "control_reserve_messages": 16,
            "control_reserve_bytes": 128 * 1024,
            "inbound_memory_per_attachment": 4 * 1024 * 1024,
            "server_inbound_memory": 128 * 1024 * 1024,
            "default_stream_credit": 256 * 1024,
            "state_delta_retention": 512,
            "clipboard_media_object": 16 * 1024 * 1024,
            "graphics_object": 16 * 1024 * 1024,
            "update_artifact_object": 256 * 1024 * 1024,
            "staged_bytes_per_server": 1024 * 1024 * 1024,
            "reconnect_nonce_ttl": 30_000,
            "metadata_aggregate": 16 * 1024,
        }
        self.assertEqual({key: limits[key] for key in required}, required)
        self.assertEqual(self.contract["field_overrides"][".axis.link.v1.StreamData.data"]["maxBytes"], 65536)
        self.assertEqual(self.contract["field_overrides"][".axis.link.v1.ReconnectProof.nonce"], {"minBytes": 32, "maxBytes": 32})
        self.assertEqual(self.contract["field_overrides"][".axis.link.v1.PeerState.attachment_id"], {"minBytes": 16, "maxBytes": 16})
        self.assertEqual(self.contract["field_overrides"][".axis.link.v1.PeerDelta.removed_attachment_ids"], {"minBytes": 16, "maxBytes": 16})
        for field in ("PortOperation.listener_id", "PortConnectPurpose.listener_id", "PortRecord.listener_id", "PortCatalogDelta.removed_listener_ids", "PortMapping.listener_id"):
            self.assertEqual(self.contract["field_overrides"][f".axis.link.v1.{field}"], {"minBytes": 32, "maxBytes": 32})

    def test_every_fixed_width_binary_identity_has_an_exact_override(self):
        overrides = self.contract["field_overrides"]
        audited = {}
        for message in re.finditer(r"\bmessage\s+(\w+)\s*\{", self.proto):
            name = message.group(1)
            end, depth = message.end(), 1
            while depth:
                depth += (self.proto[end] == "{") - (self.proto[end] == "}")
                end += 1
            body = self.proto[message.end():end - 1]
            for field in re.finditer(r"(?:repeated\s+|optional\s+)?bytes\s+(\w+)\s*=", body):
                field_name = field.group(1)
                width = None
                if "listener_id" in field_name:
                    width = 32
                elif field_name == "nonce" or field_name.endswith("sha256") or field_name == "state_digest":
                    width = 32
                elif any(token in field_name for token in ("attachment_id", "client_instance_id", "server_instance_id", "process_epoch", "server_lineage")):
                    width = 16
                elif name == "UpdateSignature" and field_name == "signature":
                    width = 64
                if width:
                    key = f".axis.link.v1.{name}.{field_name}"
                    audited[key] = width
                    self.assertIsNotNone(overrides.get(key), key)
                    self.assertEqual({bound: overrides[key][bound] for bound in ("minBytes", "maxBytes")}, {"minBytes": width, "maxBytes": width}, key)
        self.assertGreaterEqual(len(audited), 40)

    def test_attachment_request_stream_handoff_matrices_are_finite(self):
        self.assertEqual(len(self.contract["attachment_transitions"]), 12)
        self.assertTrue(any("exactly once" in row[2] for row in self.contract["attachment_transitions"]))
        self.assertEqual(len(self.contract["request_transitions"]), 11)
        self.assertTrue(any("deadline deterministically precedes Cancel" in row[2] for row in self.contract["request_transitions"]))
        self.assertTrue(any("committed=true" in row[2] for row in self.contract["request_transitions"]))
        self.assertEqual(len(self.contract["stream_transitions"]), 16)
        self.assertEqual({row[0] for row in self.contract["stream_state_body_matrix"]}, {"StreamOpen", "StreamAccept", "StreamData", "StreamCredit", "StreamHalfClose", "StreamFinish", "StreamComplete", "StreamAbort"})
        self.assertTrue(all("same state" in row[2] for row in self.contract["stream_transitions"] if row[1].startswith("legal ")))
        self.assertTrue(any("Abort wins" in row[2] for row in self.contract["stream_transitions"]))
        handoff = self.contract["handoff_transitions"]
        self.assertEqual(len(handoff), 15)
        self.assertTrue(any("permanently disables old readers/writers" in row[2] for row in handoff))
        self.assertTrue(any("orphan/duplicate nonce" in row[1] for row in handoff))

    def test_bootstrap_and_update_are_finite_and_cryptographic(self):
        bootstrap = self.contract["bootstrap"]
        self.assertEqual(bootstrap["states"], ["PROBE_TARGET", "OFFER_SIGNED_MANIFEST", "TRANSFER_ARTIFACT", "VERIFY", "ATOMIC_INSTALL", "START_LINK_SERVER", "EXIT"])
        self.assertEqual(bootstrap["target_os"], ["TARGET_OS_LINUX", "TARGET_OS_MACOS", "TARGET_OS_WINDOWS"])
        self.assertEqual(bootstrap["target_arch"], ["TARGET_ARCH_X86_64", "TARGET_ARCH_AARCH64"])
        self.assertEqual(bootstrap["channels"], ["UPDATE_CHANNEL_STABLE", "UPDATE_CHANNEL_PREVIEW"])
        self.assertEqual(len(bootstrap["stable_errors"]), 10)
        self.assertEqual(len(bootstrap["transitions"]), 10)
        self.assertIn("u32-be signed-envelope length 1..16512", bootstrap["stdin_framing"])
        self.assertIn("unknown/reserved fields", bootstrap["signature_envelope"])
        self.assertIn("caller command", bootstrap["forbidden"])
        update = self.contract["update"]
        self.assertIn("AXIS-UPDATE-MANIFEST-V1", update["signature"])
        self.assertIn("deterministic Prost re-encode byte equality", update["canonical_manifest"])
        self.assertIn("strictly greater", update["anti_rollback"])
        self.assertIn("UpdateManifest.key_id equals one verifying signature ID", update["key_admission"])
        self.assertIn("both old and new", update["key_retirement"])
        self.assertIn("only then switch activation", update["activation_order"])
        self.assertIn("prior_signed_artifact", update["rollback"])
        self.assertEqual(update["phases"], ["PREPARE", "VERIFY", "READY", "COMMIT", "OWNED"])
        self.assertEqual(len(self.contract["update_transitions"]), 15)
        self.assertEqual({row[0] for row in self.contract["update_transitions"] if row[0].startswith("recovery ")}, {"recovery PREPARE", "recovery VERIFIED/READY", "recovery COMMIT", "recovery OWNED", "recovery ROLLBACK_BEGIN", "recovery FAILED"})

    def test_stream_authorization_requires_role_capability_and_purpose_grant(self):
        roles = self.contract["roles"]
        grants = self.contract["stream_grants"]
        rows = self.contract["stream_authorization"]
        purposes = {"port_connect", "clipboard_blob", "file_object", "artifact", "graphics_blob", "terminal_input", "terminal_output", "event_feed"}
        self.assertEqual({row["purpose"] for row in rows}, purposes)
        for row in rows:
            self.assertIn(row["direction"], {"BIDIRECTIONAL", "CLIENT_TO_SERVER", "SERVER_TO_CLIENT"})
            for role in row["roles"]:
                self.assertIn(row["capability"], roles[role], (row["purpose"], role))
                self.assertIn(row["purpose"], grants[role], (row["purpose"], role))
        for role, role_grants in grants.items():
            for purpose in role_grants:
                self.assertTrue(any(role in row["roles"] and purpose == row["purpose"] for row in rows), (role, purpose))

    def test_reconnect_nonce_handoff_has_no_orphan_transfer_shape(self):
        self.assertRegex(self.proto, r"message TransferableReconnectNonce\s*\{[^}]*ReconnectNonceIssue issue = 1;[^}]*bytes issuer_attachment_id = 2;[^}]*TransportPrincipal principal = 3;")
        self.assertIn("repeated TransferableReconnectNonce transferable_nonces = 7;", self.proto)
        self.assertNotIn("repeated ReconnectNonceIssue transferable_nonces", self.proto)
        self.assertTrue(any("each nonce is unique" in row[2] for row in self.contract["handoff_transitions"]))
        self.assertTrue(any("principal mismatch" in row[1] for row in self.contract["handoff_transitions"]))

    def test_update_and_handoff_durable_records_are_typed(self):
        for required in (
            "message SignedUpdateManifest",
            "message UpdateSignature",
            "message UpdateArtifactIdentity",
            "message UpdateJournalRecord",
            "message HandoffOwnershipRecord",
            "UpdateChannel channel = 3;",
            "TargetOs target_os = 15;",
            "TargetArch target_arch = 16;",
        ):
            self.assertIn(required, self.proto)
        self.assertIn("optional UpdateArtifactIdentity prior_signed_artifact = 10;", self.proto)
        self.assertIn("HandoffOwnershipRecord ownership_record = 10;", self.proto)
        self.assertIn("HandoffOwnershipRecord ownership = 1;", self.proto)

    def test_protojson_schema_is_canonical_and_rejects_unknowns(self):
        defs = self.schema["$defs"]
        envelope = defs["axis.link.v1.Envelope"]
        self.assertFalse(envelope["additionalProperties"])
        self.assertEqual(envelope["properties"]["messageId"]["type"], "string")
        self.assertEqual(envelope["properties"]["serverInstanceId"]["contentEncoding"], "base64")
        self.assertEqual(defs["axis.link.v1.Priority"]["enum"][1], "PRIORITY_CONTROL")
        self.assertFalse(defs["axis.link.v1.Request"]["additionalProperties"])

    def test_descriptor_schema_and_proto_hashes_match(self):
        expected = {}
        for line in HASHES.read_text().splitlines():
            digest, path = line.split("  ", 1)
            expected[path] = digest
        for path, digest in expected.items():
            actual = hashlib.sha256((ROOT / path).read_bytes()).hexdigest()
            self.assertEqual(actual, digest, path)

    def test_package_contains_every_hashed_axis_link_artifact(self):
        packaged = set(
            subprocess.run(
                ["cargo", "package", "--list", "--allow-dirty"],
                cwd=ROOT,
                check=True,
                capture_output=True,
                text=True,
            ).stdout.splitlines()
        )
        hashed = {
            line.split("  ", 1)[1]
            for line in HASHES.read_text().splitlines()
            if line.strip()
        }
        self.assertEqual([], sorted(hashed - packaged))

    def test_external_process_consumes_framed_protobuf_and_protojson(self):
        result = subprocess.run(
            [sys.executable, str(ROOT / "scripts/axis_link_external_consumer.py"), "--root", str(ROOT)],
            check=True,
            text=True,
            capture_output=True,
        )
        evidence = json.loads(result.stdout)
        self.assertEqual(evidence["request_id"], 1)
        self.assertEqual(evidence["operation"], "OPERATION_PING")
        self.assertEqual(evidence["operation_codes"], 120)
        self.assertEqual(evidence["protojson"], "canonical")

    def test_architecture_allowlist_is_exactly_inventory_source_sites(self):
        allowlist = json.loads((ROOT / "docs/next/schema/axis-link-v1-architecture-allowlist.json").read_text())
        source_ids = {key for key, value in self.inventory["entries"].items() if value["kind"] == "source_site"}
        self.assertEqual(set(allowlist["sites"]), source_ids)
        self.assertEqual(len(self.inventory["entries"]), self.mapping["entry_count"])
        self.assertEqual(allowlist["site_count"], len(source_ids))
        self.assertTrue(allowlist["deny_by_default"])
        self.assertEqual(allowlist["final_client_server_allowlist"], ["axis.link.v1.carrier"])
        targets = {site["final_target"] for site in allowlist["sites"].values()}
        self.assertFalse(any(target.startswith(("migration.", "explicit_removal.", "transport.raw_")) for target in targets))
        self.assertTrue(all(
            target == "axis.link.v1.carrier"
            or target.startswith(("exception.bootstrap.", "exception.server_handoff.", "exception.administrative.", "in_process."))
            for target in targets
        ))

    def test_task7_migration_matrix_is_complete_and_current(self):
        from scripts.task7_migration_matrix import OUTPUT, render

        document = OUTPUT.read_text()
        self.assertEqual(document, render())
        self.assertEqual(document.count("| MIGRATED |"), 93)
        methods = {
            operation["schema_audit"]["legacy_method"]
            for operation in self.contract["operations"]
            if operation.get("schema_audit", {}).get("legacy_method")
        }
        self.assertEqual(
            {match.group(1) for match in re.finditer(r"\| `([^`]+)` \| MIGRATED \|", document)},
            methods,
        )
        for status in ("LOCAL_IN_PROCESS", "SELECTED_SESSION_LINK", "REMOVED", "DELETED"):
            self.assertIn(status, document)

    def test_task7_has_no_json_listener_translator_or_dynamic_api_tunnel(self):
        api_client = (ROOT / "src/api/client.rs").read_text()
        api_cli = (ROOT / "src/cli/api.rs").read_text()
        main = (ROOT / "src/main.rs").read_text()
        self.assertFalse((ROOT / "src/api/server.rs").exists())
        self.assertNotIn("read_json_line", api_client)
        self.assertNotIn("serde_json", api_client)
        self.assertNotIn("host-control", main)
        self.assertNotIn("serve_stdio", main)
        self.assertNotIn('"request" =>', api_cli)
        self.assertNotIn('"call" =>', api_cli)
        self.assertIn('"schema" =>', api_cli)
        self.assertIn('"snapshot" =>', api_cli)
        self.assertFalse((ROOT / "src/host_control.rs").exists())

    def test_task7_clients_use_only_axis_socket_path_and_no_raw_plugin_socket(self):
        production = [
            path
            for path in (ROOT / "src").rglob("*.rs")
            if path.name not in {"legacy.rs", "legacy_client_transport.rs"}
        ]
        for path in production:
            source = path.read_text()
            non_test = re.split(r"#\[cfg\([^\]]*test", source, maxsplit=1)[0]
            self.assertNotIn("AXIS_CLIENT_SOCKET_PATH", non_test)
        for path in (ROOT / "src/integration/assets").rglob("*"):
            if path.is_file():
                source = path.read_text(errors="ignore")
                self.assertNotIn("AXIS_CLIENT_SOCKET_PATH", source)
                self.assertNotRegex(source, r"(?:UnixStream|NamedPipeClient|net\.connect|createConnection)\s*\(")

    def test_task11_link_operations_have_no_compatibility_bridge(self):
        root = ROOT / "src/server/link_operations"
        source = "\n".join(
            path.read_text()
            for path in root.glob("*.rs")
            if path.name != "mod.rs"
        )
        for token in (
            "dispatch_api_request",
            "ResponseResult",
            "serde_json",
            "api::schema::Method",
            "api::schema::Request",
            "compat::dispatch",
        ):
            self.assertNotIn(token, source)
        dispatcher = (root / "mod.rs").read_text()
        self.assertNotIn("mod compat", dispatcher)
        self.assertNotIn("mod pane;", dispatcher)
        self.assertIn("ErrorCode::UnsupportedOperation", dispatcher)
        self.assertIn("every_registered_operation_has_exactly_one_typed_owner", dispatcher)

    def test_task11_legacy_tui_modules_are_absent_without_path_aliases(self):
        legacy = {
            "src/api/server.rs",
            "src/api/subscriptions.rs",
            "src/api/wait.rs",
            "src/client/input.rs",
            "src/client/input/windows_vti.rs",
            "src/client/legacy.rs",
            "src/server/legacy_client_transport.rs",
            "src/server/link_operations/compat.rs",
            "src/server/link_operations/pane.rs",
            "src/server/socket_paths.rs",
            "src/server/clipboard_image.rs",
            "src/protocol/wire.rs",
            "src/remote/port_forward.rs",
            "src/server/tcp_gateway.rs",
            "src/host_control.rs",
            "scripts/smoke_live_handoff_sessions.sh",
        }
        for relative in legacy:
            self.assertFalse((ROOT / relative).exists(), relative)
        names = {Path(relative).name for relative in legacy}
        aliases = []
        for path in (ROOT / "src").rglob("*.rs"):
            aliases.extend(
                (path.relative_to(ROOT).as_posix(), alias)
                for alias in re.findall(r'#\s*\[\s*path\s*=\s*"([^"]+)"\s*\]', path.read_text())
                if Path(alias).name in names
            )
        self.assertEqual(aliases, [])


if __name__ == "__main__":
    unittest.main()
