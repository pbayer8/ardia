import datetime
import pathlib
import sys
import tempfile
import unittest

sys.dont_write_bytecode = True
sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))

import linux_formats


class PluginSandboxDependencyTest(unittest.TestCase):
    def runtime(self, scratch, launcher):
        runtime = pathlib.Path(scratch) / 'tree' / 'usr' / 'lib' / 'ardia'
        runtime.mkdir(parents=True)
        if launcher:
            (runtime / linux_formats.PLUGIN_LAUNCHER).write_bytes(b'launcher')
        return runtime

    def test_a_package_with_the_plugin_launcher_needs_bubblewrap(self):
        with tempfile.TemporaryDirectory() as scratch:
            runtime = self.runtime(scratch, True)
            self.assertEqual(linux_formats.plugin_sandbox_packages(runtime), ['bubblewrap'])
            spec = linux_formats.rpm_spec('0.3.0', set(), pathlib.Path(scratch) / 'tree', datetime.datetime(2026, 12, 4, tzinfo=datetime.timezone.utc))
            self.assertIn('Requires: bubblewrap', spec.splitlines())

    def test_a_package_without_the_launcher_needs_no_sandbox(self):
        with tempfile.TemporaryDirectory() as scratch:
            runtime = self.runtime(scratch, False)
            self.assertEqual(linux_formats.plugin_sandbox_packages(runtime), [])
            spec = linux_formats.rpm_spec('0.3.0', set(), pathlib.Path(scratch) / 'tree', datetime.datetime(2026, 12, 4, tzinfo=datetime.timezone.utc))
            self.assertNotIn('Requires: bubblewrap', spec.splitlines())


if __name__ == '__main__':
    unittest.main()
