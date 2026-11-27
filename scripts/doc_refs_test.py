"""Tests for scripts/doc_refs.py, the `path:line` ratchet.

    python3 scripts/doc_refs_test.py

Two jobs: the parser counts what it says it counts, and the repo's documents
are within their frozen baselines. The second one is the guard — a review, an
ADR or a commit body that adds `src/app.rs:1234` fails `./scripts/check.sh`
instead of quietly writing the next stale offset.
"""

import contextlib
import io
import os
import sys
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

import doc_refs


class ParserTest(unittest.TestCase):
    def test_a_path_and_line_is_one_reference(self):
        self.assertEqual(doc_refs.refs_in("see `src/ui.rs:745`"), ["src/ui.rs:745"])

    def test_a_range_counts_once(self):
        self.assertEqual(doc_refs.refs_in("`src/app.rs:2073–2487`"), ["src/app.rs:2073"])

    def test_a_symbol_reference_is_not_a_line_reference(self):
        self.assertEqual(doc_refs.refs_in("`src/app.rs::exec_command`"), [])

    def test_a_bare_file_name_is_not_a_line_reference(self):
        # The baseline only holds `src/…` refs; a bare `app.rs:12` is prose.
        self.assertEqual(doc_refs.refs_in("`app.rs:12`"), [])

    def test_several_references_keep_file_order(self):
        text = "src/a.rs:1 then src/b.rs:2 and src/a.rs:3"
        self.assertEqual(
            doc_refs.refs_in(text), ["src/a.rs:1", "src/b.rs:2", "src/a.rs:3"]
        )


class AuditTest(unittest.TestCase):
    def test_a_file_at_its_baseline_passes(self):
        over = doc_refs.audit({"docs/adr/x.md": 1})
        self.assertEqual([path for path, _, _ in over if path == "docs/adr/x.md"], [])

    def test_a_missing_baseline_allows_nothing(self):
        # Every real document has a baseline; a new one starts at zero.
        over = doc_refs.audit({})
        self.assertTrue(over, "the repo's 109 refs must exceed an empty baseline")

    def test_report_exits_non_zero_and_names_the_file(self):
        err = io.StringIO()
        with contextlib.redirect_stderr(err):
            code = doc_refs.report([("docs/adr/0060-cell-alignment.md", ["src/ui.rs:1"], 0)])
        self.assertEqual(code, 1)
        self.assertIn("baseline 0", err.getvalue())
        self.assertIn("src/ui.rs:1", err.getvalue())
        self.assertIn("path::symbol", err.getvalue())


class RepositoryTest(unittest.TestCase):
    def test_the_repository_is_within_its_baselines(self):
        over = doc_refs.audit()
        self.assertEqual(
            over,
            [],
            "convert the new reference to `path::symbol`; the ratchet only shrinks",
        )


if __name__ == "__main__":
    unittest.main()
