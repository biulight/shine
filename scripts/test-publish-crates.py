"""Exercise Cargo's actual upload body against an isolated loopback sparse registry."""

import contextlib
import hashlib
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import importlib.util
import json
import os
from pathlib import Path
import struct
import subprocess
import tempfile
import threading
import unittest
from unittest.mock import patch


spec = importlib.util.spec_from_file_location(
    "publisher", Path(__file__).with_name("publish-crates.py")
)
publisher = importlib.util.module_from_spec(spec)
spec.loader.exec_module(publisher)
VERSION = "1.2.3-rc.1"


class Registry(BaseHTTPRequestHandler):
    def reply(self, status, body=b""):
        self.send_response(status)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        registry = self.server
        name = self.path.rsplit("/", 1)[-1]
        if self.path == "/config.json":
            self.reply(
                200, json.dumps({"api": registry.url, "dl": registry.url}).encode()
            )
        elif self.path.startswith("/sh/in/") and name in registry.entries:
            entry = registry.entries[name]
            if (
                name == "shine-core"
                and registry.stale_reads
                and self.headers["User-Agent"].startswith("Python-urllib/")
            ):
                registry.stale_reads -= 1
                entry = dict(entry, vers="1.0.0")
            self.reply(200, json.dumps(entry).encode() + b"\n")
        elif self.path.endswith("/download"):
            self.reply(200, registry.archives[self.path.split("/")[1]])
        else:
            self.reply(404)

    def do_PUT(self):
        if self.path != "/api/v1/crates/new":
            return self.reply(404)
        body = self.rfile.read(int(self.headers["Content-Length"]))
        meta_len = struct.unpack_from("<I", body)[0]
        meta = json.loads(body[4 : 4 + meta_len])
        size = struct.unpack_from("<I", body, 4 + meta_len)[0]
        archive = body[8 + meta_len :]
        name = meta["name"]
        self.server.uploads.append(name)
        if name == self.server.reject:
            return self.reply(403)
        if len(archive) != size or name in self.server.entries:
            return self.reply(400)
        self.server.archives[name] = archive
        self.server.entries[name] = {
            "name": name,
            "vers": meta["vers"],
            "deps": [],  # Only the dependency-free core is resolved from this index.
            "features": {},
            "yanked": False,
            "cksum": hashlib.sha256(archive).hexdigest(),
        }
        self.reply(400 if name == self.server.fail_after_upload else 200, b"{}")

    def log_message(self, *args):
        pass


class PublishCrates(unittest.TestCase):
    def setUp(self):
        registry = ThreadingHTTPServer(("127.0.0.1", 0), Registry)
        self.addCleanup(registry.server_close)
        threading.Thread(target=registry.serve_forever, daemon=True).start()
        self.addCleanup(registry.shutdown)
        self.registry = registry
        registry.url = f"http://127.0.0.1:{registry.server_port}"
        registry.uploads = []
        registry.entries = {}
        registry.archives = {}
        registry.reject = None
        registry.fail_after_upload = None
        registry.stale_reads = 0
        root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.enterContext(contextlib.chdir(root))
        self.enterContext(patch.object(publisher, "REGISTRY", "fixture"))
        self.enterContext(patch.object(publisher, "INDEX", registry.url))
        self.sleep = self.enterContext(patch.object(publisher, "sleep"))
        self.enterContext(
            patch.dict(
                os.environ,
                CARGO_HOME=str(root / "cargo-home"),
                CARGO_REGISTRIES_FIXTURE_INDEX=f"sparse+{registry.url}/",
                CARGO_REGISTRIES_FIXTURE_TOKEN="local-fixture",
                RELEASE_TAG=f"v{VERSION}",
            )
        )
        Path(".cargo").mkdir()
        Path(".cargo/config.toml").write_text(
            f'[registries.fixture]\nindex = "sparse+{registry.url}/"\n'
            '[registry]\nglobal-credential-providers = ["cargo:token"]\n'
            '[source.crates-io]\nreplace-with = "fixture"\n'
        )
        Path("Cargo.toml").write_text(
            '[workspace]\nmembers = ["core", "cli"]\nresolver = "2"\n'
            f'[workspace.package]\nversion = "{VERSION}"\n'
        )
        for member in ("core", "cli"):
            path = Path(member)
            (path / "src").mkdir(parents=True)
            (path / "src/lib.rs").write_text(
                "pub const X: u8 = 1;\n"
                if member == "core"
                else "pub use shine_core::X;\n"
            )
            manifest = (
                f'[package]\nname = "shine-{member}"\nversion.workspace = true\n'
                'edition = "2021"\nlicense = "MIT"\ndescription = "test fixture"\n'
                'publish = ["fixture"]\n'
            )
            if member == "cli":
                manifest += (
                    f'[dependencies]\nshine-core = {{ path = "../core", '
                    f'version = "={VERSION}", registry = "fixture" }}\n'
                )
            (path / "Cargo.toml").write_text(manifest)
        subprocess.run(["cargo", "generate-lockfile", "--offline"], check=True)

    def test_upload_bytes_index_delay_and_completed_retry(self):
        self.registry.stale_reads = 2
        publisher.main()
        self.assertEqual(self.sleep.call_count, 2)
        publisher.main()
        self.assertEqual(self.registry.uploads, ["shine-core", "shine-cli"])

    def test_partial_failure_resume_and_conflict(self):
        self.registry.reject = "shine-cli"
        with self.assertRaisesRegex(ValueError, "shine-cli.*still absent"):
            publisher.main()
        self.registry.reject = None
        publisher.main()
        self.assertEqual(
            self.registry.uploads, ["shine-core", "shine-cli", "shine-cli"]
        )
        Path("core/src/lib.rs").write_text("pub const CHANGED: bool = true;\n")
        with self.assertRaisesRegex(ValueError, "shine-core.*SHA-256 conflict"):
            publisher.main()
        self.assertEqual(len(self.registry.uploads), 3)

    def test_failed_response_after_registry_accepts_upload(self):
        self.registry.fail_after_upload = "shine-core"
        publisher.main()
        self.assertEqual(self.registry.uploads, ["shine-core", "shine-cli"])

    def test_query_failure_never_submits(self):
        missing_checksum = json.dumps({"name": "shine-core", "vers": VERSION}).encode()
        for status, body in (
            (503, b""),
            (200, b""),
            (200, b"garbled"),
            (200, missing_checksum),
        ):
            with self.subTest(status=status, body=body), patch.object(
                Registry, "do_GET", lambda handler: handler.reply(status, body)
            ):
                with self.assertRaises((ValueError, OSError)):
                    publisher.main()
                self.assertEqual(self.registry.uploads, [])


if __name__ == "__main__":
    unittest.main()
