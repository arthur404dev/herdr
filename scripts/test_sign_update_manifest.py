import argparse
import base64
import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest

from scripts import sign_update_manifest as signer


class UpdateManifestSignerTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        self.private = self.root / "private.pem"
        self.public = self.root / "public.pem"
        subprocess.run(
            ["openssl", "genpkey", "-algorithm", "ED25519", "-out", self.private],
            check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
        )
        self.private.chmod(0o600)
        subprocess.run(
            ["openssl", "pkey", "-in", self.private, "-pubout", "-out", self.public],
            check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
        )

    def tearDown(self):
        self.tmp.cleanup()

    @staticmethod
    def metadata(**updates):
        values = dict(
            key_id="stable-2026", channel="stable", version="1.2.3", build_id="v1.2.3",
            protocol_major_min=1, protocol_major_max=2, protocol_minor_max=3,
            target_triple="x86_64-unknown-linux-musl", size=1234,
            sha256="00" * 32, created=1700000000, expires=1700086400, sequence=1002003,
        )
        values.update(updates)
        return argparse.Namespace(**values)

    def test_known_canonical_manifest_vector(self):
        encoded = signer.encode_manifest(self.metadata())
        self.assertEqual(
            encoded.hex(),
            "0801120b737461626c652d3230323618012205312e322e332a0676312e322e333001380240034a197838365f36342d756e6b6e6f776e2d6c696e75782d6d75736c50d2095a2000000000000000000000000000000000000000000000000000000000000000006080e2cfaa06688085d5aa067093943d7801800101",
        )

    def invoke(self, public=None, **updates):
        metadata = self.metadata(**updates)
        command = [
            "python3", "scripts/sign_update_manifest.py", "--key-id", metadata.key_id,
            "--channel", metadata.channel, "--version", metadata.version, "--build-id", metadata.build_id,
            "--protocol-major-min", str(metadata.protocol_major_min), "--protocol-major-max", str(metadata.protocol_major_max),
            "--protocol-minor-max", str(metadata.protocol_minor_max), "--target-triple", metadata.target_triple,
            "--size", str(metadata.size), "--sha256", metadata.sha256, "--created", str(metadata.created),
            "--expires", str(metadata.expires), "--sequence", str(metadata.sequence),
            "--public-key", str(public or self.public), "--private-key-fd", "3",
        ]
        with self.private.open("rb") as key:
            command[-1] = str(key.fileno())
            return subprocess.run(command, pass_fds=(key.fileno(),), stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)

    def test_signs_verifies_and_outputs_only_public_envelope(self):
        result = self.invoke()
        self.assertEqual(result.returncode, 0, result.stderr)
        output = json.loads(result.stdout)
        self.assertEqual(set(output), {"key_id", "channel", "version", "build_id", "target_triple", "size", "sha256", "anti_rollback_sequence", "signed_manifest"})
        self.assertTrue(base64.b64decode(output["signed_manifest"], validate=True))
        self.assertNotIn(self.private.read_text(), result.stdout + result.stderr)
        self.assertEqual(set(self.root.iterdir()), {self.private, self.public})

    def test_rejects_bad_signature_target_and_sequence(self):
        other_private = self.root / "other.pem"
        other_public = self.root / "other-public.pem"
        subprocess.run(["openssl", "genpkey", "-algorithm", "ED25519", "-out", other_private], check=True)
        subprocess.run(["openssl", "pkey", "-in", other_private, "-pubout", "-out", other_public], check=True)
        self.assertNotEqual(self.invoke(public=other_public).returncode, 0)
        self.assertNotEqual(self.invoke(target_triple="armv7-linux").returncode, 0)
        self.assertNotEqual(self.invoke(sequence=0).returncode, 0)


if __name__ == "__main__":
    unittest.main()
