"""Regression controls for judge discrimination and workspace isolation."""

import json
from pathlib import Path
import sys
import tempfile
import unittest

from judge import LIB, MAIN, scripted_edits
from run import Tape, Trial, wire


class RepairRegression(unittest.TestCase):
    def trial(self, task):
        scratch = tempfile.TemporaryDirectory(prefix="tessera-repair-test-")
        self.addCleanup(scratch.cleanup)
        return Trial(BINARY, Path(scratch.name), Tape(None), task, "source", 2903, None)

    def submit(self, trial):
        return json.loads(trial.send(wire({"action": "submit"})))

    def test_rejects_both_partial_multi_edits(self):
        for path in (LIB, MAIN):
            with self.subTest(path=path):
                trial = self.trial("multi")
                edits = scripted_edits("multi", trial.original)
                trial.edit({path: edits[path]})
                self.assertGreater(self.submit(trial)["failures"]["behavior"], 0)
                trial.edit(edits)
                self.assertTrue(self.submit(trial)["passed"])

    def test_contract_cannot_be_weakened_at_library(self):
        trial = self.trial("contract")
        with self.assertRaises(ValueError):
            trial.edit({LIB: trial.original[LIB].replace("    requires n ≥ 4\n", "")})
        self.assertEqual((trial.directory / LIB).read_text(), trial.original[LIB])
        self.assertIn("check", self.submit(trial)["failures"])

    def test_source_request_and_edit_allowlist(self):
        trial = self.trial("multi")
        for path in ("../escaped.tes", "report/tessera.toml"):
            result = json.loads(trial.send(wire({
                "action": "edit", "files": {MAIN: "", path: "invalid edit"},
            })))
            self.assertIn("error", result)
            self.assertEqual(trial.files, trial.original)
            self.assertEqual((trial.directory / MAIN).read_text(), trial.original[MAIN])

    def test_numerical_repair_keeps_checked_overflow(self):
        trial = self.trial("numerical")
        self.assertGreater(self.submit(trial)["failures"]["behavior"], 0)
        trial.edit(scripted_edits("numerical", trial.original))
        self.assertEqual(trial.cli("run", [3e38] * 3)["error"]["operation"], "sum")
        self.assertTrue(self.submit(trial)["passed"])

    def test_behavior_without_sharing_fails(self):
        trial = self.trial("sharing")
        self.assertEqual(self.submit(trial)["failures"], {"sharing": 1})
        trial.edit(scripted_edits("sharing", trial.original))
        self.assertTrue(self.submit(trial)["passed"])


if __name__ == "__main__":
    BINARY = Path(sys.argv.pop(1)).resolve()
    unittest.main()
