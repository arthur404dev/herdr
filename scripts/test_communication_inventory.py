import copy, json, shutil, tempfile, unittest
from pathlib import Path

from scripts import communication_inventory as inventory


class CommunicationInventoryTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.data = json.loads(inventory.MANIFEST.read_text())

    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.root = Path(self.temp.name)
        shutil.copytree(inventory.ROOT / "src", self.root / "src")
        shutil.copytree(inventory.ROOT / "scripts", self.root / "scripts")
        # src includes the production integration assets and manifests; copy proto separately for wire regressions.
        shutil.copytree(inventory.ROOT / "proto", self.root / "proto")
        for name in ("Cargo.toml", "Cargo.lock"):
            shutil.copy2(inventory.ROOT / name, self.root / name)

    def tearDown(self):
        self.temp.cleanup()

    def append(self, source):
        path = self.root / "src/main.rs"
        path.write_text(path.read_text() + "\n" + source + "\n")

    def assert_rogue(self, source, primitive):
        self.append(source)
        with self.assertRaisesRegex(ValueError, "unclassified production sites"):
            inventory.validate(self.data, self.root)
        self.assertTrue(any(e["primitive"] == primitive for e in inventory.source_sites(self.root).values()))

    def test_committed_inventory_matches_production_and_doc(self):
        inventory.check()
        self.assertTrue(self.data["entries"])
        self.assertFalse(
            any(
                entry.get("classification") == "DELETE"
                for entry in self.data["entries"].values()
            )
        )

    def test_live_tui_terminal_entry_paths_are_link_only(self):
        live_paths = [
            "src/client/mod.rs",
            "src/server/client_accept.rs",
            "src/server/client_transport.rs",
            "src/server/headless.rs",
            "src/server/render_stream.rs",
            "src/server/autodetect.rs",
            "src/main.rs",
            "src/remote/bridge.rs",
            "src/remote/unix.rs",
        ]
        forbidden = (
            "ClientMessage",
            "ServerMessage",
            "bincode",
            "FramingError",
            "read_message(",
            "write_message(",
            "client::legacy",
            "compatibility_transport::",
            "legacy_client_transport::",
            "swap_with_app_state",
            "with_app_client_surface",
        )
        for relative in live_paths:
            source = inventory.rust_without_tests((inventory.ROOT / relative).read_text())
            for token in forbidden:
                with self.subTest(path=relative, token=token):
                    self.assertNotIn(token, source)

        for relative in inventory.LEGACY_FILES:
            self.assertFalse((inventory.ROOT / relative).exists(), relative)
        self.assertNotIn("mod legacy", (inventory.ROOT / "src/client/mod.rs").read_text())
        self.assertNotIn(
            "mod legacy_client_transport",
            (inventory.ROOT / "src/server/mod.rs").read_text(),
        )
        carrier = (inventory.ROOT / "src/protocol/axis_link_v1/carrier.rs").read_text()
        self.assertIn("crate::api::link_socket_path()", carrier)

    def test_every_wire_api_variant_and_semantic_payload_is_present(self):
        entries = self.data["entries"]
        for kind, (path, name, _direction) in inventory.ENUMS.items():
            expected = {f"message:{kind}:{v}" for v in inventory.enum_variants(path, name)}
            self.assertEqual(expected, {k for k in entries if k.startswith(f"message:{kind}:")})
        declarations = [e for e in entries.values() if e["kind"] == "semantic_type"]
        self.assertTrue(any(e["item"] == "SubscriptionEventKind" for e in declarations))
        self.assertTrue(any(e["item"] == "SubscriptionEventData" for e in declarations))
        self.assertTrue(any(e["item"] == "AttachmentState" for e in declarations))
        self.assertTrue(any("id:" in e["declaration"] for e in declarations))

    def test_system_random_read_is_in_process(self):
        key, entropy = next(
            (key, site) for key, site in inventory.source_sites(self.root).items()
            if (site.get("path"), site.get("symbol"), site.get("primitive"))
            == ("src/server/client_transport.rs", "fill", "framing_read")
        )
        self.assertEqual(
            inventory.initial_source_classification(key, entropy),
            ("IN_PROCESS_NO_BOUNDARY", "local_process", "OS entropy read for typed reconnect nonce; not client-server IPC"),
        )

    def test_deleted_port_transports_cannot_return(self):
        self.assertFalse((inventory.ROOT / "src/remote/port_forward.rs").exists())
        self.assertFalse((inventory.ROOT / "src/server/tcp_gateway.rs").exists())
        for relative in ("src/remote.rs", "src/remote/bridge.rs", "src/remote/host.rs", "src/remote/transport.rs", "src/remote/unix.rs"):
            source = inventory.rust_without_tests((inventory.ROOT / relative).read_text())
            for token in ("GatewayForward", "PORT_GATEWAY", "AXIS_PORT_GATEWAY", 'arg("-L")'):
                with self.subTest(path=relative, token=token):
                    self.assertNotIn(token, source)
        bridge = (inventory.ROOT / "src/remote/transport.rs").read_text()
        self.assertNotIn("gateway:", bridge)

    def test_recurrence_guards_reject_wire_framing_endpoint_and_gateway_regressions(self):
        (self.root / "scripts/legacy-endpoint.sh").write_text("AXIS_CLIENT_SOCKET_PATH=/tmp/axis.sock\n")
        with self.assertRaisesRegex(ValueError, "legacy endpoint or gateway forwarding remains"):
            inventory.validate(self.data, self.root)
        (self.root / "scripts/legacy-endpoint.sh").unlink()
        (self.root / "scripts/test_legacy_endpoint.sh").write_text("AXIS_CLIENT_SOCKET_PATH=/tmp/axis.sock\n")
        with self.assertRaisesRegex(ValueError, "legacy endpoint or gateway forwarding remains"):
            inventory.validate(self.data, self.root)
        (self.root / "scripts/test_legacy_endpoint.sh").unlink()

        boundary = self.root / "src/server/client_transport.rs"
        for source in (
            "serde_json::to_writer(std::io::sink(), &());",
            "serde_json::from_slice::<()>(b\"\");",
            "let _: &dyn std::io::BufRead = &reader;",
            "let _ = std::io::BufReader::new(reader);",
            "reader.read_line(&mut String::new());",
            "reader.read_until(b'\\n', &mut Vec::new());",
            "reader.read_to_end(&mut Vec::new());",
            "reader.read_to_string(&mut String::new());",
            "reader.lines();",
            "read_message(&mut reader);",
            "write_message(&mut writer);",
            "bincode::decode_from_slice(bytes, config);",
        ):
            boundary.write_text(boundary.read_text() + f"\nfn rogue_framing() {{ {source} }}\n")
            with self.subTest(source=source), self.assertRaisesRegex(ValueError, "legacy framing remains at Link boundary"):
                inventory.validate(self.data, self.root)
            boundary.write_text(boundary.read_text().rsplit("\nfn rogue_framing()", 1)[0] + "\n")

        proto = self.root / "proto/axis_link_v1.proto"
        proto.write_text(proto.read_text() + "\n// auto_forward_ports\n")
        with self.assertRaisesRegex(ValueError, "Link wire compatibility payload remains"):
            inventory.validate(self.data, self.root)
        proto.write_text(proto.read_text().replace("\n// auto_forward_ports\n", "\n"))

        (self.root / "scripts/legacy-gateway.sh").write_text("ssh -L 9000:localhost:9000 host\n")
        with self.assertRaisesRegex(ValueError, "legacy endpoint or gateway forwarding remains"):
            inventory.validate(self.data, self.root)

    def test_bincode_dependency_is_rejected(self):
        cargo = self.root / "Cargo.toml"
        cargo.write_text(cargo.read_text() + '\nbincode = "2"\n')
        with self.assertRaisesRegex(ValueError, "legacy bincode dependency remains"):
            inventory.validate(self.data, self.root)

    def test_legacy_path_alias_is_rejected(self):
        legacy = "src/protocol/wire.rs"
        caller = self.root / "src/protocol/resurrect.rs"
        caller.write_text('#[path = "wire.rs"] mod resurrected;\n')
        self.assertFalse((self.root / legacy).exists())
        with self.assertRaisesRegex(ValueError, r"legacy #\[path\] alias remains"):
            inventory.validate(self.data, self.root)

    def test_signed_bootstrap_exception_is_exact(self):
        discovered = inventory.source_sites()
        expected = {
            key
            for key, site in discovered.items()
            if (site["path"], site["symbol"], site["primitive"])
            in inventory.BOOTSTRAP_SITES
        }
        actual = {
            key
            for key, entry in self.data["entries"].items()
            if entry.get("kind") == "source_site"
            and entry.get("classification") == "BOOTSTRAP_EXCEPTION"
        }
        self.assertEqual(actual, expected)
        grammar = self.data["exception_grammar"]["bootstrap"]
        self.assertEqual(set(grammar["site_ids"]), expected)
        self.assertEqual(grammar["operations"], ["probe", "install"])
        self.assertEqual(
            grammar["messages"],
            ["AXIS_BOOTSTRAP/1", "STATE", "READY", "ERROR", "signed_manifest", "artifact"],
        )
        self.assertFalse(
            any(
                self.data["entries"][key]["classification"] == "BOOTSTRAP_EXCEPTION"
                for key in self.data["entries"]
                if key.startswith("source:src/session.rs:")
                or key.startswith("source:src/server/autodetect.rs:")
                or "spawn_windows_client_accept_thread" in key
            )
        )

    def test_administrative_exception_is_closed_and_seed_cannot_bless_new_site(self):
        entries = self.data["entries"]
        actual = {
            key for key, entry in entries.items()
            if entry.get("kind") == "source_site"
            and entry.get("classification") == "ADMINISTRATIVE_EXCEPTION"
        }
        self.assertEqual(actual, inventory.ADMINISTRATIVE_SITE_IDS)

        changed = copy.deepcopy(self.data)
        changed["entries"][next(iter(actual))]["reason"] = "changed"
        with self.assertRaisesRegex(ValueError, "administrative exception metadata mismatch"):
            inventory.validate(changed, self.root)

        path = self.root / "src/server/update.rs"
        path.write_text(path.read_text() + "\nfn rogue_update_site(writer: &mut impl Write) { let _ = writer.write_all(b\"x\"); }\n")
        discovered = inventory.source_sites(self.root)
        baseline = inventory.source_sites(inventory.ROOT)
        added = next(key for key in discovered if key not in baseline)
        manifested = copy.deepcopy(self.data)
        manifested["entries"][added] = {**discovered[added], **inventory.ADMINISTRATIVE_FIELDS}
        with self.assertRaisesRegex(ValueError, "exact administrative exception IDs mismatch"):
            inventory.validate(manifested, self.root)
        with self.assertRaisesRegex(ValueError, "unclassified production sites"):
            inventory.seed(self.root)

    def test_release_and_preview_builds_require_cutover_guard(self):
        justfile = (inventory.ROOT / "justfile").read_text()
        self.assertRegex(justfile, r"(?m)^ci .*communication-inventory")
        self.assertRegex(justfile, r"(?m)^axis-link-cutover-release-guard: .*communication-inventory.*link-schema-check")
        for workflow in ("release.yml", "preview.yml"):
            source = (inventory.ROOT / ".github/workflows" / workflow).read_text()
            self.assertIn("cutover-guard:", source)
            self.assertRegex(source, r"needs:.*cutover-guard")
            self.assertIn("just axis-link-cutover-release-guard", source)

    def test_write_cannot_auto_bless_rogue_listener_framing_or_helper(self):
        before = set(inventory.source_sites(self.root))
        self.append(r'''
fn rogue_listener() { let _ = TcpListener::bind("127.0.0.1:0"); }
fn rogue_framing(reader: &mut impl Read) { let _ = reader.read_exact(&mut [0; 4]); }
fn rogue_helper() { let _ = std::process::Command::new("axis-helper"); }
''')
        added = {key: site for key, site in inventory.source_sites(self.root).items() if key not in before}
        self.assertEqual({"tcp_socket", "framing_read", "process_spawn"}, {site["primitive"] for site in added.values()})
        for key, site in added.items():
            with self.subTest(key=key), self.assertRaisesRegex(ValueError, "cannot be auto-classified"):
                inventory.initial_source_classification(key, site)

    def test_exact_libc_socketpair_mutation_is_rejected(self):
        self.assert_rogue("fn rogue(){ unsafe { libc::socketpair(libc::AF_UNIX, libc::SOCK_STREAM, 0, std::ptr::null_mut()); } }", "socketpair")

    def test_rogue_inherited_communication_fd_remains_rejected(self):
        self.assert_rogue("fn rogue(fd: i32){ let _ = unsafe { UnixStream::from_raw_fd(fd) }; }", "inherited_fd")

    def test_filesystem_descriptor_primitives_are_exact_reviewed_sites(self):
        primitives = {
            "inherited_fd",
            "filesystem_openat",
            "filesystem_mkdirat",
            "filesystem_linkat",
            "filesystem_unlinkat",
            "filesystem_dirfd",
        }
        sites = [
            entry
            for entry in self.data["entries"].values()
            if entry.get("path") == "src/protocol/axis_link_v1/staging.rs"
            and (entry.get("primitive", "").startswith("filesystem_")
                 or entry.get("primitive") == "inherited_fd")
        ]
        self.assertEqual(primitives, {entry["primitive"] for entry in sites})
        self.assertTrue(all(entry["classification"] == "IN_PROCESS_NO_BOUNDARY" for entry in sites))
        self.assertTrue(all(entry["surface"] == "platform_filesystem_safety" for entry in sites))
        self.assertTrue(all(entry["owner"] == "in_process_storage" for entry in sites))
        self.assertEqual(
            set(inventory.STAGING_SAFETY_SITES),
            {
                key
                for key, entry in self.data["entries"].items()
                if entry.get("path") == "src/protocol/axis_link_v1/staging.rs"
                and entry.get("kind") == "source_site"
            },
        )

    def test_staging_regeneration_rejects_new_fd_openat_and_socket_calls(self):
        path = self.root / "src/protocol/axis_link_v1/staging.rs"
        cases = [
            "fn rogue_fd(fd: i32) { let _ = unsafe { std::fs::File::from_raw_fd(fd) }; }",
            "fn rogue_openat(fd: i32) { unsafe { libc::openat(fd, c\"x\".as_ptr(), 0, 0); } }",
            "fn rogue_socket() { unsafe { libc::socket(libc::AF_UNIX, libc::SOCK_STREAM, 0); } }",
        ]
        for source in cases:
            with self.subTest(source=source):
                original = path.read_text()
                path.write_text(original + "\n" + source + "\n")
                with self.assertRaisesRegex(ValueError, "unclassified staging safety sites"):
                    inventory.seed(self.root)
                path.write_text(original)

    def test_staging_allowlist_stale_entry_fails_regeneration(self):
        path = self.root / "src/protocol/axis_link_v1/staging.rs"
        path.write_text(path.read_text().replace("libc::linkat(", "libc::link(", 1))
        with self.assertRaisesRegex(ValueError, "stale staging safety sites"):
            inventory.seed(self.root)

    def test_arbitrary_accept_and_clap_command_are_not_false_positives(self):
        before = set(inventory.source_sites(self.root))
        self.append("fn harmless(value: Acceptor, cmd: clap::Command) { let _ = value.accept(); let _ = clap::Command::new(\"x\"); }")
        self.assertEqual(before, set(inventory.source_sites(self.root)))

    def test_rogue_child_stdio_named_pipe_and_endpoint_env_are_rejected(self):
        cases = [
            ("fn rogue(){ let _ = Stdio::piped(); }", "child_stdio"),
            (r'fn rogue(){ let _ = r"\\.\pipe\axis-rogue"; }', "named_pipe"),
            ('fn rogue(){ let _ = "AXIS_SOCKET_PATH"; }', "endpoint_env"),
        ]
        for source, primitive in cases:
            with self.subTest(primitive=primitive):
                with tempfile.TemporaryDirectory() as d:
                    root=Path(d); shutil.copytree(inventory.ROOT/"src",root/"src")
                    for name in ("Cargo.toml", "Cargo.lock"): shutil.copy2(inventory.ROOT/name, root/name)
                    path=root/"src/main.rs"; path.write_text(path.read_text()+"\n"+source+"\n")
                    with self.assertRaisesRegex(ValueError,"unclassified production sites"): inventory.validate(self.data,root)
                    self.assertTrue(any(e["primitive"]==primitive for e in inventory.source_sites(root).values()))

    def test_multiline_and_commented_call_syntax_cannot_escape(self):
        cases = [
            ("UnixListener\n /* gap */ :: bind(\"/tmp/x\")", "unix_socket"),
            ("TcpListener /* gap */\n ::bind::<&str>(\"127.0.0.1:0\")", "tcp_socket"),
            ("ListenerOptions\n :: /* gap */ new().create_sync()", "interprocess_socket"),
            ("libc\n ::socketpair(libc::AF_UNIX, 0, 0, p)", "socketpair"),
            ("std::process\n ::Command::new(\"axis\")", "process_spawn"),
            ("Stdio\n ::piped()", "child_stdio"),
            ("cmd.env(AXIS_SOCKET_PATH, value)", "endpoint_env"),
            ("ssh.arg(\"-L\").arg(value)", "helper_template"),
        ]
        self.append("\n".join(f"fn multiline_rogue_{i}() {{ let _ = {call}; }}" for i,(call,_) in enumerate(cases)))
        with self.assertRaisesRegex(ValueError,"unclassified production sites"):
            inventory.validate(self.data,self.root)
        primitives={e["primitive"] for e in inventory.source_sites(self.root).values()}
        self.assertTrue({primitive for _,primitive in cases} <= primitives)

    def test_multiline_call_fingerprint_covers_later_arguments(self):
        path=self.root/"src/fingerprint_probe.rs"
        path.write_text('fn probe() { let _ = TcpListener\n::bind(\n"127.0.0.1:1"\n); }\n')
        first={k:v for k,v in inventory.source_sites(self.root).items() if v["path"]=="src/fingerprint_probe.rs"}
        path.write_text(path.read_text().replace(":1",":2"))
        second={k:v for k,v in inventory.source_sites(self.root).items() if v["path"]=="src/fingerprint_probe.rs"}
        self.assertNotEqual(set(first),set(second))

    def test_call_fingerprint_ignores_whitespace_and_comments(self):
        path=self.root/"src/fingerprint_probe.rs"
        path.write_text('fn probe() { TcpListener::bind(nested::<u8>("127.0.0.1:1")); }\n')
        first={k for k,v in inventory.source_sites(self.root).items() if v["path"]=="src/fingerprint_probe.rs"}
        path.write_text('fn probe() { TcpListener /* layout */\n :: bind( nested :: < u8 > ("127.0.0.1:1") ); }\n')
        second={k for k,v in inventory.source_sites(self.root).items() if v["path"]=="src/fingerprint_probe.rs"}
        self.assertEqual(first,second)

    def test_nested_and_same_line_calls_have_distinct_fingerprints(self):
        path=self.root/"src/fingerprint_probe.rs"
        path.write_text('fn probe() { TcpListener::bind(addr(1)); TcpListener::bind(addr(2)); }\n')
        sites=[v for v in inventory.source_sites(self.root).values() if v["path"]=="src/fingerprint_probe.rs"]
        self.assertEqual(2,len(sites)); self.assertEqual(2,len({v["anchor"] for v in sites}))

    def test_unterminated_or_oversized_call_fails_closed(self):
        path=self.root/"src/fingerprint_probe.rs"
        path.write_text('fn probe() { TcpListener::bind(' + 'x' * inventory.MAX_SITE_BYTES)
        with self.assertRaisesRegex(ValueError,"unterminated or oversized communication call"):
            inventory.source_sites(self.root)

    def test_comments_and_strings_are_not_calls(self):
        before=set(inventory.source_sites(self.root))
        self.append(r'''fn harmless() {
            // UnixListener :: bind("/tmp/x");
            let _ = "TcpListener::bind(127.0.0.1:0)";
            let _ = r#"std::process::Command::new(\"axis\")"#;
            /* ListenerOptions::new().create_sync(); Stdio::piped(); */
        }''')
        self.assertEqual(before,set(inventory.source_sites(self.root)))

    def test_cfg_predicates_exclude_only_items_requiring_test(self):
        source=r'''
#[cfg(all(test, unix))]
mod nested {
    fn hidden() { UnixListener::bind("/tmp/hidden"); }
    #[cfg(any(all(test, unix), all(test, windows)))]
    fn also_hidden() { TcpListener::bind("127.0.0.1:0"); }
}
#[cfg_attr(any(unix, not(unix)), cfg(test))]
fn cfg_attr_hidden() { Stdio::piped(); }
#[cfg(
    all(
        test,
        any(unix, windows),
    )
)]
fn multiline_hidden() { std::process::Command::new("axis"); }
#[cfg(any(test, unix))]
fn production_on_unix() { UdpSocket::bind("127.0.0.1:0"); }
#[cfg(not(test))]
fn production_not_test() { TcpListener::bind("127.0.0.1:0"); }
'''
        before=inventory.source_sites(self.root); self.append(source)
        added={k:e for k,e in inventory.source_sites(self.root).items() if k not in before}
        self.assertEqual({"udp_socket","tcp_socket"},{e["primitive"] for e in added.values()})
        self.assertTrue(all(e["symbol"] in {"production_on_unix","production_not_test"} for e in added.values()))

    def test_test_only_struct_field_does_not_hide_following_production(self):
        source=r'''
struct Probe {
    #[cfg(test)]
    program: PathBuf,
}
fn visible_after_field() { std::process::Command::new("axis"); }
'''
        before=inventory.source_sites(self.root); self.append(source)
        added=[e for k,e in inventory.source_sites(self.root).items() if k not in before]
        self.assertEqual(1,len(added)); self.assertEqual("visible_after_field",added[0]["symbol"])

    def test_nested_test_function_is_removed_without_hiding_following_production(self):
        source=r'''
mod outer {
    #[cfg(all(unix, test))]
    fn hidden() {
        if true { UnixStream::connect("/tmp/hidden"); }
    }
    fn visible() { UnixStream::connect("/tmp/visible"); }
}
'''
        before=inventory.source_sites(self.root); self.append(source)
        added=[e for k,e in inventory.source_sites(self.root).items() if k not in before]
        self.assertEqual(1,len(added)); self.assertEqual("visible",added[0]["symbol"])

    def test_stale_removed_and_moved_site_are_rejected(self):
        stale = copy.deepcopy(self.data)
        source_id = next(k for k,e in stale["entries"].items() if e["kind"] == "source_site" and e["category"] == "production" and e["anchor"] in (self.root/e["path"]).read_text())
        stale["entries"]["source:src/main.rs:gone:tcp_socket:deadbeefdead:1"] = copy.deepcopy(stale["entries"][source_id])
        with self.assertRaisesRegex(ValueError, "stale reviewed sites"):
            inventory.validate(stale, self.root)
        site=self.data["entries"][source_id]; path=self.root/site["path"]
        path.write_text(path.read_text().replace(site["anchor"], "", 1))
        with self.assertRaisesRegex(ValueError, "(?:unclassified production sites|stale reviewed sites)"):
            inventory.validate(self.data,self.root)

    def test_exception_grammar_is_closed_and_exact(self):
        data=copy.deepcopy(self.data)
        data["exception_grammar"]["bootstrap"]["site_ids"].append("source:rogue")
        with self.assertRaisesRegex(ValueError,"finite exception allowlist mismatch"): inventory.validate(data,self.root)
        source=[(k,e) for k,e in self.data["entries"].items() if e["kind"]=="source_site"]
        allowed={k for g in self.data["exception_grammar"].values() for k in g["site_ids"]}
        expected={k for k,e in source if e["classification"] in {"BOOTSTRAP_EXCEPTION","SERVER_HANDOFF_EXCEPTION","ADMINISTRATIVE_EXCEPTION"} or e["category"] in {"pty_internal","test_only"}}
        self.assertEqual(expected,allowed)

    def test_test_only_boundary_is_exact_not_path_heuristic(self):
        files=self.data["exception_grammar"]["test_only"]["files"]
        self.assertEqual(sorted(inventory.TEST_ONLY_FILES), files)
        self.assertNotIn("tests/", files)
        ids=self.data["exception_grammar"]["test_only"]["site_ids"]
        self.assertTrue(ids)
        self.assertTrue(all(self.data["entries"][key]["category"]=="test_only" for key in ids))


if __name__ == "__main__": unittest.main()
