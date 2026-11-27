"""Tests for scripts/survey.py, the numbers a review quotes.

    python3 scripts/survey_test.py

The tool exists because a review counted its facts with one-off heredocs and
shipped six wrong numbers; a wrong count here is worse than no count, so each
definition it prints is pinned below.
"""

import os
import sys
import tempfile
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

import survey


SOURCE = """use std::fmt;

pub struct Stuff {
    /// 說明：`{}` 這種大括號不算欄位。
    #[allow(dead_code)]
    pub alpha: u8,
    beta: String,
    pub(crate) gamma: Vec<u8>,
}

impl Stuff {
    pub fn shown(&self) -> u8 {
        self.alpha
    }

    fn hidden(&self) -> &String {
        &self.beta
    }

    pub(crate) fn shared(&self) -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn one() {
        assert!(true);
    }

    #[test]
    fn two() {}
}
"""


class LineCountTest(unittest.TestCase):
    def test_the_internal_test_module_is_the_boundary(self):
        with tempfile.TemporaryDirectory() as directory:
            path = os.path.join(directory, "unit.rs")
            with open(path, "w", encoding="utf-8") as handle:
                handle.write(SOURCE)
            production, test, total = survey.line_counts(path)
        self.assertEqual(production + test, total)
        self.assertEqual(total, len(SOURCE.splitlines()))
        self.assertGreater(production, 0)
        self.assertGreater(test, 0)

    def test_a_cfg_test_use_is_not_the_boundary(self):
        text = "#[cfg(test)]\nuse crate::model::Selection;\n\nfn keep() {}\n"
        lines = text.splitlines()
        self.assertEqual(survey.test_module_start(lines), len(lines))

    def test_a_tests_file_is_all_test_surface(self):
        for relative in (
            os.path.join("src", "tests", "open.rs"),
            os.path.join("src", "tests.rs"),
            os.path.join("src", "test_support.rs"),
        ):
            self.assertTrue(survey.is_test_file(os.path.join(survey.REPO, relative)))
        self.assertFalse(survey.is_test_file(os.path.join(survey.REPO, "src", "app.rs")))


class FunctionCountTest(unittest.TestCase):
    def test_public_split(self):
        # shown, hidden, shared, and the two test fns: one `pub`, one `pub(crate)`.
        self.assertEqual(survey.function_counts(SOURCE), (5, 1, 1))

    def test_a_doc_comment_is_not_a_definition(self):
        text = "/// fn pretend() {}\n// fn also_pretend() {}\nfn real() {}\n"
        self.assertEqual(survey.function_counts(text), (1, 0, 0))


class FieldCountTest(unittest.TestCase):
    def test_doc_comments_and_attributes_are_not_fields(self):
        self.assertEqual(survey.field_counts(SOURCE, "Stuff"), (3, 2))

    def test_an_unknown_struct_is_reported(self):
        self.assertIsNone(survey.field_counts(SOURCE, "Missing"))


class TestCountTest(unittest.TestCase):
    def test_only_test_attributes_count(self):
        self.assertEqual(survey.test_count(SOURCE), 2)


if __name__ == "__main__":
    unittest.main()
