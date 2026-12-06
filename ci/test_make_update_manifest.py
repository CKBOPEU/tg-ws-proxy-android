import hashlib
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

from make_update_manifest import make_manifest

class ManifestTest(unittest.TestCase):
    def test_hash_and_length_match_the_exact_apk(self):
        with TemporaryDirectory() as work:
            apk = Path(work) / "tg-ws-proxy-1.3.5-universal.apk"
            body = b"fixture apk bytes"
            apk.write_bytes(body)
            self.assertEqual(make_manifest("v1.3.5", apk), {
                "schema": 1, "tag": "v1.3.5",
                "sha256": hashlib.sha256(body).hexdigest(), "size": len(body),
            })

    def test_rejects_nonstable_wrong_asset_or_empty_apk(self):
        with TemporaryDirectory() as work:
            apk = Path(work) / "tg-ws-proxy-1.3.5-universal.apk"
            apk.touch()
            with self.assertRaises(ValueError):
                make_manifest("v1.3.5", apk)
            apk.write_bytes(b"fixture")
            for tag in ("v1.3.5-beta.1", "v1.3.4", "v1.3.5.dev"):
                with self.subTest(tag=tag), self.assertRaises(ValueError):
                    make_manifest(tag, apk)
