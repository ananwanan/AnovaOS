# SPDX-License-Identifier: Apache-2.0
# Verify GCC checkpoint admission rejects changed source/arithmetic bytes before stage reuse.
import hashlib
import json
from pathlib import Path
import subprocess
import tempfile
import unittest

import m18_gcc as gcc


class GccCheckpointTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        self.files = {
            'gcc-source': {'gcc/tree.c': b'original compiler source\n'},
            'gcc-math': {'lib/libgmp.a': b'original arithmetic library\n'},
        }
        for folder, files in self.files.items():
            records = {}
            for name, data in files.items():
                path = self.root / folder / name
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_bytes(data)
                records[name] = {'sha256': hashlib.sha256(data).hexdigest(), 'bytes': len(data)}
            (self.root / folder / 'INPUTS.json').write_text(json.dumps({'files': records}))
        self.retained = self.root / 'gcc-out/stage1/cc1'
        self.retained.parent.mkdir(parents=True)
        self.retained.write_bytes(b'prior sealed compiler\n')
        # Execute the real startup and admission guard; stop before any compiler is invoked.
        recipe = Path(gcc.__file__).with_suffix('.sh').read_text()
        self.admission = recipe.split('# A stable CC/CXX path', 1)[0]
        self.admission = self.admission.replace('root=/persist/m18', 'root="$CHECKPOINT_ROOT"')

    def admit(self):
        return subprocess.run(['/bin/sh', '-c', self.admission],
                              env={'CHECKPOINT_ROOT': str(self.root)},
                              stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)

    def test_original_inputs_are_accepted_and_bind_both_manifests(self):
        identity = gcc.checkpoint_inputs(self.root)
        sums = self.root / 'gcc-inputs.sha256'
        self.assertEqual(identity, hashlib.sha256(sums.read_bytes()).hexdigest())
        self.assertEqual(len(sums.read_text().splitlines()), 4)
        result = self.admit()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.retained.read_bytes(), b'prior sealed compiler\n')

    def test_changed_source_library_or_manifest_rejects_before_reuse(self):
        gcc.checkpoint_inputs(self.root)
        for name in ('gcc-source/gcc/tree.c', 'gcc-math/lib/libgmp.a',
                     'gcc-source/INPUTS.json', 'gcc-math/INPUTS.json'):
            with self.subTest(name=name):
                path = self.root / name
                original = path.read_bytes()
                path.write_bytes(original.replace(b'original', b'modified') + b' ')
                result = self.admit()
                self.assertNotEqual(result.returncode, 0)
                self.assertIn('source or arithmetic inputs changed', result.stderr)
                self.assertEqual(self.retained.read_bytes(), b'prior sealed compiler\n')
                path.write_bytes(original)

    def test_missing_source_or_checksum_list_rejects_before_reuse(self):
        gcc.checkpoint_inputs(self.root)
        for name in ('gcc-source/gcc/tree.c', 'gcc-inputs.sha256'):
            with self.subTest(name=name):
                path = self.root / name
                original = path.read_bytes()
                path.unlink()
                self.assertNotEqual(self.admit().returncode, 0)
                self.assertEqual(self.retained.read_bytes(), b'prior sealed compiler\n')
                path.write_bytes(original)

    def test_preparation_rejects_changed_inputs_and_retains_existing_list(self):
        source = self.root / 'gcc-source/gcc/tree.c'
        original = source.read_bytes()
        source.write_bytes(b'changed compiler source\n')
        with self.assertRaisesRegex(RuntimeError, 'Changed GCC checkpoint input'):
            gcc.checkpoint_inputs(self.root)
        self.assertFalse((self.root / 'gcc-inputs.sha256').exists())
        source.write_bytes(original)
        gcc.checkpoint_inputs(self.root)
        with self.assertRaises(FileExistsError):
            gcc.checkpoint_inputs(self.root)

    def test_preparation_rejects_unsafe_manifest_paths(self):
        path = self.root / 'gcc-source/INPUTS.json'
        for name in ('../escape', '/absolute', 'gcc/../escape', 'gcc//tree.c',
                     'gcc/./tree.c', 'gcc/tree.c\nextra', 'INPUTS.json', '.'):
            with self.subTest(name=name):
                path.write_text(json.dumps({'files': {name: {'sha256': '0' * 64, 'bytes': 0}}}))
                with self.assertRaisesRegex(RuntimeError, 'Invalid GCC checkpoint input'):
                    gcc.checkpoint_inputs(self.root)
                self.assertFalse((self.root / 'gcc-inputs.sha256').exists())


if __name__ == '__main__':
    unittest.main()
