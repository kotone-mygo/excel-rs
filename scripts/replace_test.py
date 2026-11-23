"""Tests for scripts/replace.py, the asserted rewrite used instead of a heredoc.

    python3 scripts/replace_test.py

The point of the script is the refusal: a heredoc that calls `str.replace`
with a mistyped anchor writes the file back unchanged and exits 0 (#201 lost
a step to a Japanese 実 typed for 實). Every path here either replaces exactly
what was asked or changes nothing and exits non-zero.
"""

import contextlib
import io
import os
import sys
import tempfile
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

import replace


def run(*argv):
    """Run the rewriter in-process; return (exit code, stdout, stderr)."""
    out, err = io.StringIO(), io.StringIO()
    with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
        code = replace.main(list(argv))
    return code, out.getvalue(), err.getvalue()


SOURCE = """fn alpha() {
    // 說明：實作未開始
    let x = 1;
}

fn beta() {
    let y = 2;
}
"""


class ReplaceTest(unittest.TestCase):
    def setUp(self):
        self.directory = tempfile.TemporaryDirectory()
        self.path = os.path.join(self.directory.name, "source.rs")
        self.write(SOURCE)

    def tearDown(self):
        self.directory.cleanup()

    def write(self, text):
        with open(self.path, "w", encoding="utf-8", newline="") as handle:
            handle.write(text)

    def read(self):
        with open(self.path, encoding="utf-8", newline="") as handle:
            return handle.read()

    def temp_path(self, name, text):
        path = os.path.join(self.directory.name, name)
        with open(path, "w", encoding="utf-8", newline="") as handle:
            handle.write(text)
        return path

    def test_one_occurrence_is_replaced_and_the_rest_is_untouched(self):
        code, out, _ = run(self.path, "--old", "let x = 1;", "--new", "let x = 3;")
        self.assertEqual(code, 0)
        self.assertIn("replaced 1 occurrence(s) (+1 -1)", out)
        self.assertEqual(self.read(), SOURCE.replace("let x = 1;", "let x = 3;"))

    def test_two_occurrences_fail_by_default_and_change_nothing(self):
        self.write("a\nb\na\n")
        code, _, err = run(self.path, "--old", "a", "--new", "X")
        self.assertEqual(code, 1)
        self.assertIn("contains 2 occurrence(s)", err)
        self.assertEqual(self.read(), "a\nb\na\n")

    def test_count_two_replaces_both(self):
        self.write("a\nb\na\n")
        code, out, _ = run(self.path, "--old", "a", "--new", "X", "--count", "2")
        self.assertEqual(code, 0)
        self.assertIn("replaced 2 occurrence(s)", out)
        self.assertEqual(self.read(), "X\nb\nX\n")

    def test_count_that_does_not_match_changes_nothing(self):
        self.write("a\nb\na\n")
        code, _, err = run(self.path, "--old", "a", "--new", "X", "--count", "3")
        self.assertEqual(code, 1)
        self.assertIn("expected 3", err)
        self.assertEqual(self.read(), "a\nb\na\n")

    def test_all_replaces_every_occurrence(self):
        self.write("a a a\n")
        code, out, _ = run(self.path, "--old", "a", "--new", "b", "--all")
        self.assertEqual(code, 0)
        self.assertIn("replaced 3 occurrence(s)", out)
        self.assertEqual(self.read(), "b b b\n")

    def test_missing_anchor_fails_and_changes_nothing(self):
        code, _, err = run(self.path, "--old", "fn gamma", "--new", "fn delta")
        self.assertEqual(code, 1)
        self.assertIn("contains 0 occurrence(s)", err)
        self.assertEqual(self.read(), SOURCE)

    def test_homoglyph_anchor_fails_loudly(self):
        # 実（日文）不是 實（中文）：實際發生過的靜默 no-op。
        code, _, err = run(self.path, "--old", "実作未開始", "--new", "other")
        self.assertEqual(code, 1)
        self.assertIn("contains 0 occurrence(s)", err)
        self.assertEqual(self.read(), SOURCE)

    def test_files_carry_multiline_text_without_shell_quoting(self):
        old_path = self.temp_path("old.txt", "fn alpha() {\n    // 說明：實作未開始\n")
        new_path = self.temp_path("new.txt", "fn alpha() {\n    // 說明：完成\n")
        code, out, _ = run(self.path, "--old-file", old_path, "--new-file", new_path)
        self.assertEqual(code, 0)
        self.assertIn("replaced 1 occurrence(s)", out)
        self.assertIn("// 說明：完成", self.read())

    def test_empty_new_deletes_the_text(self):
        code, out, _ = run(self.path, "--old", "    let y = 2;\n", "--new", "")
        self.assertEqual(code, 0)
        self.assertIn("replaced 1 occurrence(s)", out)
        self.assertNotIn("let y = 2;", self.read())

    def test_empty_old_is_a_usage_error(self):
        code, _, err = run(self.path, "--old", "", "--new", "x")
        self.assertEqual(code, 2)
        self.assertIn("nothing to anchor on", err)
        self.assertEqual(self.read(), SOURCE)

    def test_count_must_be_positive(self):
        with self.assertRaises(SystemExit) as caught:
            run(self.path, "--old", "a", "--new", "b", "--count", "0")
        self.assertEqual(caught.exception.code, 2)

    def test_missing_old_file_is_reported(self):
        code, _, err = run(self.path, "--old-file", "/nonexistent/old.txt", "--new", "x")
        self.assertEqual(code, 2)
        self.assertIn("replace.py:", err)
        self.assertEqual(self.read(), SOURCE)

    def test_dry_run_prints_the_diff_and_writes_nothing(self):
        code, out, _ = run(self.path, "--old", "let y = 2;", "--new", "let y = 9;", "--dry-run")
        self.assertEqual(code, 0)
        self.assertIn("-    let y = 2;", out)
        self.assertIn("+    let y = 9;", out)
        self.assertIn("would replace 1 occurrence(s)", out)
        self.assertEqual(self.read(), SOURCE)

    def test_crlf_and_the_rest_of_the_file_survive_byte_for_byte(self):
        with open(self.path, "wb") as handle:
            handle.write(b"first\r\ntarget\r\nlast\r\n")
        code, _, _ = run(self.path, "--old", "target", "--new", "hit")
        self.assertEqual(code, 0)
        with open(self.path, "rb") as handle:
            self.assertEqual(handle.read(), b"first\r\nhit\r\nlast\r\n")

    def test_mode_is_preserved(self):
        os.chmod(self.path, 0o755)
        code, _, _ = run(self.path, "--old", "let x = 1;", "--new", "let x = 4;")
        self.assertEqual(code, 0)
        self.assertEqual(os.stat(self.path).st_mode & 0o777, 0o755)


if __name__ == "__main__":
    unittest.main()
