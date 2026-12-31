# SPDX-License-Identifier: Apache-2.0
# Check bounded archive selection, checksums, offline dependencies and publication rejection.
import hashlib
import io
import json
from pathlib import Path
import tarfile
import tempfile
import unittest
from unittest.mock import patch

import m18_cargo_tree as graph
import m18_stage0 as stage


class Stage0Tests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.base = Path(temp.name)
        self.dest = self.base / "inputs"
        self.dest.mkdir()

    def select(self, entries):
        path = self.base / "fixture.tar"
        with tarfile.open(path, "w") as tar:
            for name, kind in entries:
                member = tarfile.TarInfo("release/" + name)
                member.type = kind
                member.size = 1 if member.isfile() else 0
                member.linkname = "../escape" if member.issym() or member.islnk() else ""
                tar.addfile(member, io.BytesIO(b"x"))
        stage.select(path, "release", self.dest, lambda name: name, 1)

    def test_only_unique_contained_regular_members(self):
        for name in ("../escape", "/absolute", "src/../bad", "src//bad", "src/./bad", r"src\bad"):
            with self.subTest(name=name), self.assertRaises(RuntimeError):
                self.select([(name, tarfile.REGTYPE)])
        for kind in (tarfile.SYMTYPE, tarfile.LNKTYPE, tarfile.FIFOTYPE, tarfile.CHRTYPE):
            with self.subTest(kind=kind), self.assertRaises(RuntimeError):
                self.select([("file", kind)])
        self.assertFalse((self.base / "escape").exists())
        with self.assertRaises(FileExistsError):
            self.select([("src/lexer", tarfile.REGTYPE)] * 2)
        self.assertEqual((self.dest / "src/lexer").read_bytes(), b"x")

    def test_selection_preserves_bytes_across_compression_formats(self):
        payloads = {
            "first": b"first\0payload\n",
            "long/" + "p" * 140: bytes(range(256)) * 4,
            "last": b"tail" * 513,
        }
        for mode in ("w", "w:gz", "w:bz2", "w:xz"):
            with self.subTest(mode=mode):
                archive = self.base / "compressed.tar"
                destination = self.dest / mode.replace(":", "-")
                with tarfile.open(archive, mode, format=tarfile.PAX_FORMAT) as tar:
                    entries = [("other/unselected", b"foreign")]
                    entries.append(("release/keep/first", payloads["first"]))
                    # Skip data larger than both the copy buffer and selection limit.
                    entries.append(("release/skipped", b"x" * (2 * 1024 * 1024)))
                    entries.extend(("release/keep/" + name, payload)
                                   for name, payload in list(payloads.items())[1:])
                    for name, payload in entries:
                        member = tarfile.TarInfo(name)
                        member.size = len(payload)
                        member.pax_headers = {"comment": "selection fixture"}
                        tar.addfile(member, io.BytesIO(payload))
                stage.select(archive, "release", destination,
                             lambda name: name[5:] if name.startswith("keep/") else None,
                             4096)
                self.assertEqual({path.relative_to(destination).as_posix(): path.read_bytes()
                                  for path in destination.rglob("*") if path.is_file()}, payloads)

    def test_compressed_rejections_retain_the_prior_member(self):
        cases = (
            ("kept", tarfile.REGTYPE, 1, FileExistsError),
            ("bad", tarfile.SYMTYPE, 0, RuntimeError),
            ("bad", tarfile.LNKTYPE, 0, RuntimeError),
            ("../escape", tarfile.REGTYPE, 1, RuntimeError),
            ("bad", tarfile.REGTYPE, 2, RuntimeError),
            ("bad", tarfile.FIFOTYPE, 0, RuntimeError),
        )
        for mode in ("w:gz", "w:bz2", "w:xz"):
            for index, (name, kind, size, error) in enumerate(cases):
                with self.subTest(mode=mode, name=name, kind=kind, size=size):
                    archive = self.base / "rejected.tar"
                    destination = self.dest / (mode.replace(":", "-") + str(index))
                    with tarfile.open(archive, mode) as tar:
                        kept = tarfile.TarInfo("release/kept")
                        kept.size = 1
                        tar.addfile(kept, io.BytesIO(b"x"))
                        bad = tarfile.TarInfo("release/" + name)
                        bad.type, bad.size, bad.linkname = kind, size, "release/kept"
                        tar.addfile(bad, io.BytesIO(b"yy"))
                    with self.assertRaises(error):
                        stage.select(archive, "release", destination, lambda name: name, 1)
                    self.assertEqual((destination / "kept").read_bytes(), b"x")
                    self.assertFalse((destination / "bad").exists())
                    self.assertFalse((self.dest / "escape").exists())

    def test_truncated_selected_member_is_rejected(self):
        import bz2
        import gzip
        import lzma

        member = tarfile.TarInfo("release/truncated")
        member.size = 1024
        truncated = member.tobuf() + b"partial"
        for name, compress in (("tar", bytes), ("gz", gzip.compress),
                               ("bz2", bz2.compress), ("xz", lzma.compress)):
            with self.subTest(format=name):
                archive = self.base / ("truncated." + name)
                archive.write_bytes(compress(truncated))
                with self.assertRaises(tarfile.ReadError):
                    stage.select(archive, "release", self.dest / name,
                                 lambda name: name, 1024)

    def test_reject_stage0_substitution_and_bad_cache(self):
        with self.assertRaisesRegex(RuntimeError, "src/stage0"):
            stage.prescribed(b"compiler_version=1.90.0\n")
        (self.base / "cache").mkdir()
        (self.base / "cache/rustc.tar.xz").write_bytes(b"changed")
        packages = {"rustc": {"name": "rustc.tar.xz", "sha256": "0" * 64,
                              "url": "https://example.invalid/rustc.tar.xz"}}
        with patch.object(stage, "WORK", self.base), self.assertRaisesRegex(RuntimeError, "checksum"):
            stage.prepare_binaries(packages, self.dest)
        self.assertEqual(list(self.dest.iterdir()), [])

    def test_lexer_closure_requires_each_registry_entry_once(self):
        lock = stage.regular(stage.FIXTURE / "Cargo.lock")
        self.assertEqual(len(stage.registry(lock)), 3)
        with self.assertRaises(RuntimeError):
            stage.registry(lock.replace(b'"memchr"', b'"other"'))
        with self.assertRaises(RuntimeError):
            stage.registry(lock + b'\n[[package]]\nname="unicode-xid"\n'
                           b'source="registry+https://github.com/rust-lang/crates.io-index"\n')

    def test_vendor_package_and_all_file_hashes(self):
        path = self.dest / "source"
        path.write_bytes(b"original")
        metadata = {"files": {"source": hashlib.sha256(b"original").hexdigest()}, "package": "ab"}
        (self.dest / ".cargo-checksum.json").write_text(json.dumps(metadata))
        stage.verify_vendor(self.dest, "ab")
        with self.assertRaisesRegex(RuntimeError, "package"):
            stage.verify_vendor(self.dest, "cd")
        path.write_bytes(b"changed")
        with self.assertRaisesRegex(RuntimeError, "inventory"):
            stage.verify_vendor(self.dest, "ab")
        path.write_bytes(b"original")
        (self.dest / "extra").touch()
        with self.assertRaisesRegex(RuntimeError, "inventory"):
            stage.verify_vendor(self.dest, "ab")

    def test_run_is_local_and_cannot_be_redirected(self):
        with self.assertRaises(RuntimeError):
            stage.prepare("../other")
        (self.base / "run-42").symlink_to(self.dest)
        with patch.object(stage, "WORK", self.base), self.assertRaisesRegex(RuntimeError, "directory"):
            stage.prepare("run-42")

    def test_runtime_selection_stays_in_one_package_and_target(self):
        self.assertEqual(stage.binary_path("cargo", "cargo/bin/cargo"), "bin/cargo")
        self.assertIsNone(stage.binary_path("rust-std", "cargo/bin/cargo"))
        self.assertIsNone(stage.binary_path("rustc", "rustc/bin/rustdoc"))
        self.assertIsNone(stage.binary_path("rustc", "rustc/lib/rustlib/other/bin/rust-lld"))
        self.assertIsNone(stage.binary_path("rust-std", "rust-std-other/lib/rustlib/other/lib/std"))


    def test_graph_unifies_repeated_edges_and_preserves_multiple_versions(self):
        lock = [{"name": "cargo", "version": "0.91.0"}]
        for v in ("1", "2"):
            path = self.dest / ("example-" + v)
            path.mkdir()
            manifest = path / "Cargo.toml"
            manifest.write_text('[package]\nlinks = "example"\n')
            files = {"Cargo.toml": stage.digest(manifest)}
            (path / ".cargo-checksum.json").write_text(json.dumps({"package": v, "files": files}))
            lock.append({"name": "example", "version": v, "checksum": v,
                         "source": "registry+https://github.com/rust-lang/crates.io-index"})
        lines = "cargo v0.91.0 (/tmp/cargo)|default\nexample v1|a,b\nexample v2|\nexample v1|b,c (*)"
        result = graph.summarize(lines, lock, self.dest, {})
        self.assertEqual(result["packages"], 3)
        self.assertEqual(result["registry"], 2)
        self.assertEqual(result["full_registry_directory_files"], 4)
        self.assertEqual(result["native_links"], {"example-1": "example", "example-2": "example"})
        self.assertEqual(result["features"]["example-1"], ["a", "b", "c"])
        self.assertEqual(result["features"]["example-2"], [])

    def test_graph_requires_cargo_and_rejects_foreign_sources(self):
        with self.assertRaisesRegex(RuntimeError, "Cargo package missing"):
            graph.summarize("example v1|", [], self.dest, {})
        lock = [{"name": "cargo", "version": "0.91.0"},
                {"name": "example", "version": "1", "source": "git+https://example.invalid"}]
        with self.assertRaisesRegex(RuntimeError, "non-registry"):
            graph.summarize("cargo v0.91.0|\nexample v1|", lock, self.dest, {})


if __name__ == "__main__":
    unittest.main()
