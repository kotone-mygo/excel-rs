"""Every `scripts/pty_cases/*.py` an ADR cites must exist.

    python3 scripts/pty_cases_test.py

`docs/agents/spec-workflow.md` § Rendered-screen acceptance asks an ADR's
acceptance note to cite the case that pins it. `c06c83c6` wrote that path
before the case existed (s682 cited it, s694 created it); a session that ended
in between would have left the next reader chasing a file that was never
written. A renamed case leaves the same dangling reference.
"""

import os
import re
import sys
import tempfile
import unittest

REPO = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
REFERENCE = re.compile(r"scripts/pty_cases/([a-z0-9_]+\.py)")


def cited_cases(root):
    """{case file name: {ADR file names that cite it}} for `root`."""
    found = {}
    adr_root = os.path.join(root, "docs", "adr")
    for directory, _, names in os.walk(adr_root):
        for name in sorted(names):
            if not name.endswith(".md"):
                continue
            path = os.path.join(directory, name)
            try:
                with open(path, encoding="utf-8") as handle:
                    text = handle.read()
            except OSError:
                continue
            for match in REFERENCE.finditer(text):
                found.setdefault(match.group(1), set()).add(name)
    return found


def missing_cases(root):
    """(case, ADRs) for every citation whose file does not exist."""
    case_root = os.path.join(root, "scripts", "pty_cases")
    missing = []
    for case, adrs in cited_cases(root).items():
        if not os.path.isfile(os.path.join(case_root, case)):
            missing.append((case, sorted(adrs)))
    return sorted(missing)


class ParserTest(unittest.TestCase):
    def test_a_citation_is_found_and_attributed(self):
        with tempfile.TemporaryDirectory() as root:
            os.makedirs(os.path.join(root, "docs", "adr"))
            os.makedirs(os.path.join(root, "scripts", "pty_cases"))
            with open(
                os.path.join(root, "docs", "adr", "0001-x.md"), "w", encoding="utf-8"
            ) as handle:
                handle.write("渲染驗收見 `scripts/pty_cases/smoke.py`。\n")
            with open(
                os.path.join(root, "scripts", "pty_cases", "smoke.py"),
                "w",
                encoding="utf-8",
            ) as handle:
                handle.write("")
            self.assertEqual(
                cited_cases(root), {"smoke.py": {"0001-x.md"}}
            )
            self.assertEqual(missing_cases(root), [])

    def test_a_citation_without_the_file_is_reported(self):
        with tempfile.TemporaryDirectory() as root:
            os.makedirs(os.path.join(root, "docs", "adr"))
            os.makedirs(os.path.join(root, "scripts", "pty_cases"))
            with open(
                os.path.join(root, "docs", "adr", "0002-y.md"), "w", encoding="utf-8"
            ) as handle:
                handle.write("see scripts/pty_cases/ghost.py\n")
            self.assertEqual(missing_cases(root), [("ghost.py", ["0002-y.md"])])

    def test_support_modules_are_cited_and_checked_like_any_other(self):
        with tempfile.TemporaryDirectory() as root:
            os.makedirs(os.path.join(root, "docs", "adr"))
            os.makedirs(os.path.join(root, "scripts", "pty_cases"))
            with open(
                os.path.join(root, "docs", "adr", "0003-z.md"), "w", encoding="utf-8"
            ) as handle:
                handle.write("helpers in scripts/pty_cases/csv_encoding_support.py\n")
            self.assertEqual(
                missing_cases(root), [("csv_encoding_support.py", ["0003-z.md"])]
            )


class RepositoryTest(unittest.TestCase):
    def test_the_repository_cites_existing_cases(self):
        self.assertEqual(missing_cases(REPO), [])

    def test_the_scan_still_finds_citations(self):
        # A broken regex would make the test above pass by finding nothing.
        self.assertGreaterEqual(len(cited_cases(REPO)), 10)


if __name__ == "__main__":
    unittest.main()
