# SPDX-License-Identifier: Apache-2.0
# Exercise fresh LLVM source preparation, cached input validation and failed publication retention.
import hashlib
import io
import json
from pathlib import Path
import tarfile
import tempfile
import unittest
from unittest.mock import patch

import m18_llvm as llvm


class LlvmPreparationTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        self.work = self.root / "build/m18-llvm"
        self.lock = self.root / "inputs.json"
        self.lock.write_text(json.dumps({"version": "1.90.0", "sources": [{"root": "release"}]}))
        self.archive = self.root / "release.tar.xz"
        self.payloads = {"LICENSE.TXT": b"fixture license", "lib/Demangle/Test.cpp": b"int test;"}
        self.files = {name: hashlib.sha256(data).hexdigest() for name, data in self.payloads.items()}
        for name, value in {"ROOT": self.root, "WORK": self.work, "RUST_WORK": self.root / "build/rust",
                            "LOCK": self.lock, "FILES": self.files}.items():
            patcher = patch.object(llvm, name, value)
            patcher.start()
            self.addCleanup(patcher.stop)
        patcher = patch.object(llvm, "cached_archive", return_value=self.archive)
        patcher.start()
        self.addCleanup(patcher.stop)
        self.write_archive()

    def write_archive(self, extra=None):
        with tarfile.open(self.archive, "w:xz") as archive:
            for name, data in self.payloads.items():
                member = tarfile.TarInfo("release/src/llvm-project/llvm/" + name)
                member.size = len(data)
                archive.addfile(member, io.BytesIO(data))
            if extra is not None:
                archive.addfile(extra)

    def test_fresh_preparation_then_cached_validation(self):
        llvm.main()
        source = self.work / "source"
        for name, data in self.payloads.items():
            self.assertEqual((source / name).read_bytes(), data)
        report = (source / "INPUTS.json").read_bytes()
        self.assertEqual(json.loads(report)["files_sha256"], self.files)
        with patch.object(llvm, "extract", side_effect=AssertionError("cached source was extracted")):
            llvm.main()
        self.assertEqual((source / "INPUTS.json").read_bytes(), report)
        self.assertEqual(list(self.work.iterdir()), [source])

    def test_bad_archive_does_not_publish_partial_source(self):
        self.files["lib/Demangle/Test.cpp"] = "0" * 64
        with self.assertRaisesRegex(RuntimeError, "Digest mismatch"):
            llvm.main()
        self.assertEqual(list(self.work.iterdir()), [])

    def test_duplicate_member_does_not_publish_partial_source(self):
        duplicate = tarfile.TarInfo("release/src/llvm-project/llvm/LICENSE.TXT")
        duplicate.type = tarfile.SYMTYPE
        duplicate.linkname = "../../outside"
        self.write_archive(duplicate)
        with self.assertRaisesRegex(RuntimeError, "Invalid selected LLVM"):
            llvm.main()
        self.assertEqual(list(self.work.iterdir()), [])

    def test_changed_cached_source_is_retained_and_rejected(self):
        llvm.main()
        source = self.work / "source"
        (source / "LICENSE.TXT").write_bytes(b"changed")
        report = (source / "INPUTS.json").read_bytes()
        with self.assertRaisesRegex(RuntimeError, "prepared source changed"):
            llvm.main()
        self.assertEqual((source / "LICENSE.TXT").read_bytes(), b"changed")
        self.assertEqual((source / "INPUTS.json").read_bytes(), report)

    def test_extra_cached_path_is_retained_and_rejected(self):
        llvm.main()
        extra = self.work / "source/unexpected"
        extra.write_bytes(b"retained")
        with self.assertRaisesRegex(RuntimeError, "unexpected or missing paths"):
            llvm.main()
        self.assertEqual(extra.read_bytes(), b"retained")


if __name__ == "__main__":
    unittest.main()
