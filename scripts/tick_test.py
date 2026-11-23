"""Tests for scripts/tick.py, the checklist contract the spec reviewer trusts.

    python3 scripts/tick_test.py

A checklist item that the implementer did not cover must not be tickable by
accident: #200's session ran the ticker with no patterns and checked off all
77 items, including one it had just noted was uncovered. The blanket tick is
now `--all`, and an empty pattern list is a usage error.
"""

import contextlib
import io
import os
import sys
import tempfile
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

import tick


CHECKLIST = """# Spec

## Implementation decisions

- [ ] add the enum
- [ ] keep the desc stable
  - note: continuation lines stay put

## Testing decisions

- [ ] a test for the enum
- [x] already done
"""

OPEN_ITEMS = 3

# Everything from `## Testing decisions` on, byte for byte: ticking the
# implementation item must not rewrite the rest of the file.
TESTING_BLOCK = (
    "## Testing decisions\n\n- [ ] a test for the enum\n- [x] already done\n"
)


def run(*argv):
    """Run the ticker in-process; return (exit code, stdout, stderr)."""
    out, err = io.StringIO(), io.StringIO()
    with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
        code = tick.main(list(argv))
    return code, out.getvalue(), err.getvalue()


class TickTest(unittest.TestCase):
    def setUp(self):
        self.directory = tempfile.TemporaryDirectory()
        self.path = os.path.join(self.directory.name, "CHECKLIST.md")
        with open(self.path, "w", encoding="utf-8") as handle:
            handle.write(CHECKLIST)

    def tearDown(self):
        self.directory.cleanup()

    def read(self):
        with open(self.path, encoding="utf-8") as handle:
            return handle.read()

    def test_no_patterns_without_all_is_a_usage_error(self):
        with self.assertRaises(SystemExit) as caught:
            run(self.path)
        self.assertEqual(caught.exception.code, 2)
        self.assertEqual(self.read(), CHECKLIST, "a refused run must not write")

    def test_all_ticks_every_open_item(self):
        code, out, _ = run(self.path, "--all")
        self.assertEqual(code, 0)
        self.assertIn(f"ticked {OPEN_ITEMS} of {OPEN_ITEMS} open (--all)", out)
        self.assertNotIn("- [ ]", self.read())

    def test_all_skips_items_that_are_already_ticked(self):
        code, out, _ = run(self.path, "--all")
        self.assertEqual(code, 0)
        self.assertIn("- [x] already done", self.read())

    def test_all_without_open_items_says_so(self):
        run(self.path, "--all")
        code, _, err = run(self.path, "--all")
        self.assertEqual(code, 1)
        self.assertIn("no open item", err)

    def test_all_and_patterns_is_a_usage_error(self):
        with self.assertRaises(SystemExit) as caught:
            run(self.path, "--all", "enum")
        self.assertEqual(caught.exception.code, 2)
        self.assertEqual(self.read(), CHECKLIST)

    def test_all_and_list_is_a_usage_error(self):
        with self.assertRaises(SystemExit) as caught:
            run(self.path, "--all", "--list")
        self.assertEqual(caught.exception.code, 2)

    def test_list_prints_the_open_items_without_touching_the_file(self):
        code, out, _ = run(self.path, "--list")
        self.assertEqual(code, 0)
        self.assertIn(f"{OPEN_ITEMS} open in the file", out)
        self.assertIn("- [ ] add the enum", out)
        self.assertEqual(self.read(), CHECKLIST)

    def test_pattern_ticks_only_the_matching_items(self):
        code, out, _ = run(self.path, "add the enum")
        self.assertEqual(code, 0)
        self.assertIn("ticked 1 of 3 open, 2 left", out)
        text = self.read()
        self.assertIn("- [x] add the enum", text)
        self.assertIn("- [ ] keep the desc stable", text)
        self.assertIn("- [ ] a test for the enum", text)

    def test_unknown_pattern_exits_nonzero_and_changes_nothing(self):
        code, _, err = run(self.path, "no such item")
        self.assertEqual(code, 1)
        self.assertIn("nothing matched", err)
        self.assertEqual(self.read(), CHECKLIST)

    def test_section_scopes_the_tick(self):
        code, _, _ = run(self.path, "--section", "Testing decisions", "test for")
        self.assertEqual(code, 0)
        text = self.read()
        self.assertIn("- [x] a test for the enum", text)
        self.assertIn("- [ ] add the enum", text)

    def test_continuation_lines_are_left_byte_for_byte(self):
        code, _, _ = run(self.path, "keep the desc")
        self.assertEqual(code, 0)
        text = self.read()
        self.assertIn("- [x] keep the desc stable", text)
        self.assertIn("  - note: continuation lines stay put", text)
        self.assertEqual(text[text.index("## Testing decisions"):], TESTING_BLOCK)


if __name__ == "__main__":
    unittest.main()
