#!/usr/bin/env python3
import pathlib
import re
import unittest

ROOT = pathlib.Path(__file__).resolve().parents[1]
LOCALE_BOUND = re.compile(r'\b(?:FromUTF8Unsafe|AsUTF8Unsafe|FromUTF16Unsafe|AsUTF16Unsafe)\b')


def helper_bodies(text):
    return re.findall(r'inline [^\n]*Path(?:From|To)UTF8\([^)]*\) \{\n(.*?)\n\}', text, re.S)


class PathConversions(unittest.TestCase):
    def test_layer_sources_convert_paths_only_through_the_helpers(self):
        found = []
        for path in sorted(ROOT.rglob('*')):
            if path.suffix not in ('.cc', '.mm', '.h') or 'tests' in path.relative_to(ROOT).parts:
                continue
            if path.name == 'ac_engine.h':
                continue
            for number, line in enumerate(path.read_text().splitlines(), 1):
                if LOCALE_BOUND.search(line):
                    found.append(f'{path.relative_to(ROOT)}:{number}: {line.strip()}')
        self.assertEqual(found, [], 'convert with ardia::PathFromUTF8 / ardia::PathToUTF8 (ac_engine.h): '
                         'on desktop Linux the Unsafe conversions go through the locale and empty a non-ASCII path '
                         'under LC_ALL=C\n' + '\n'.join(found))

    def test_the_helpers_convert_only_on_windows(self):
        bodies = helper_bodies((ROOT / 'ac_engine.h').read_text())
        self.assertEqual(len(bodies), 2)
        for body in bodies:
            windows, posix = body.split('#else')
            self.assertIn('#if BUILDFLAG(IS_WIN)', windows)
            self.assertRegex(windows, LOCALE_BOUND)
            self.assertNotRegex(posix, LOCALE_BOUND)
        self.assertIn('return base::FilePath(utf8);', bodies[0])
        self.assertIn('return path.value();', bodies[1])


if __name__ == '__main__':
    unittest.main()
