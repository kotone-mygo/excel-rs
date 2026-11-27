"""Tests for scripts/diff_lint.py, the duplicated-comment guard.

    python3 scripts/diff_lint_test.py

The shape it exists for is real: a copy-paste rewrite leaves the same doc line
twice in a row, every Rust check stays green, and the review finds it two
commits later. The rules are narrow on purpose, so most of this file pins what
does *not* fail.
"""

import os
import sys
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

import diff_lint


def patch(*hunks, path="src/app.rs"):
    """A one-file patch; each hunk is the text after the `@@` line."""
    lines = [
        f"diff --git a/{path} b/{path}",
        f"--- a/{path}",
        f"+++ b/{path}",
    ]
    lines.extend(hunks)
    return "\n".join(lines) + "\n"


DUPLICATE = "    /// 回傳剪貼簿與選取碰到合併的旗標；後者只供狀態列尾註"


class DuplicateTest(unittest.TestCase):
    def test_two_added_identical_comments(self):
        text = patch(
            "@@ -1,0 +1,2 @@",
            "+" + DUPLICATE,
            "+" + DUPLICATE,
        )
        self.assertEqual(diff_lint.violations(text), [("src/app.rs", 2, DUPLICATE)])

    def test_an_added_comment_duplicating_the_context_above(self):
        # The real artifact: the payload inserted a second copy of a doc line
        # that was already there, so only one of the two is an added line.
        text = patch(
            "@@ -1,1 +1,2 @@",
            " " + DUPLICATE,
            "+" + DUPLICATE,
        )
        self.assertEqual(diff_lint.violations(text), [("src/app.rs", 2, DUPLICATE)])

    def test_the_reported_line_is_the_new_file_line(self):
        text = patch(
            "@@ -20,1 +20,2 @@",
            " " + DUPLICATE,
            "+" + DUPLICATE,
        )
        self.assertEqual(diff_lint.violations(text), [("src/app.rs", 21, DUPLICATE)])


class AllowedTest(unittest.TestCase):
    def test_different_comments_in_a_row(self):
        text = patch(
            "@@ -1,0 +1,2 @@",
            "+" + DUPLICATE,
            "+    /// 下一行說別的事，長度也夠長",
        )
        self.assertEqual(diff_lint.violations(text), [])

    def test_duplicated_code_is_not_a_comment(self):
        text = patch(
            "@@ -1,0 +1,2 @@",
            "+        return None;",
            "+        return None;",
        )
        self.assertEqual(diff_lint.violations(text), [])

    def test_a_short_comment_may_repeat(self):
        text = patch(
            "@@ -1,0 +1,2 @@",
            "+    // ok",
            "+    // ok",
        )
        self.assertEqual(diff_lint.violations(text), [])

    def test_a_new_file_does_not_inherit_the_previous_one(self):
        text = "\n".join(
            [
                "--- a/src/a.rs",
                "+++ b/src/a.rs",
                "@@ -1,0 +1,1 @@",
                "+" + DUPLICATE,
                "--- a/src/b.rs",
                "+++ b/src/b.rs",
                "@@ -1,0 +1,1 @@",
                "+" + DUPLICATE,
            ]
        )
        self.assertEqual(diff_lint.violations(text), [])

    def test_a_new_hunk_does_not_inherit_the_previous_one(self):
        text = patch(
            "@@ -1,0 +1,1 @@",
            "+" + DUPLICATE,
            "@@ -40,0 +41,1 @@",
            "+" + DUPLICATE,
        )
        self.assertEqual(diff_lint.violations(text), [])

    def test_a_removed_line_is_not_in_the_new_file(self):
        text = patch(
            "@@ -1,2 +1,1 @@",
            " " + DUPLICATE,
            "-" + DUPLICATE,
        )
        self.assertEqual(diff_lint.violations(text), [])


if __name__ == "__main__":
    unittest.main()
