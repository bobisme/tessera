"""Regression controls for judge discrimination and workspace isolation."""

from contextlib import redirect_stdout
import io
import json
from pathlib import Path
import sys
import tempfile
import unittest

from interfaces import cli_directory, relay, requests, run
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

    def test_cli_relay_retains_path_bound_context_and_counts_errors(self):
        with tempfile.TemporaryDirectory() as scratch, redirect_stdout(io.StringIO()):
            log = Path(scratch) / "trial.jsonl"
            relay(BINARY, "test", "shape", "cli", log, None)
            relay(BINARY, "test", "shape", "cli", log, wire({"action": "context"}))
            relay(BINARY, "test", "shape", "cli", log, "{")
            original = log.read_text()
            rows = [json.loads(row) for row in original.splitlines()]
            context = json.loads(rows[0]["text"])["entryContext"]["context"]
            refresh = json.loads(rows[2]["text"])["context"]
            self.assertEqual(context, refresh)
            self.assertLessEqual(context["cost"], context["budget"])
            replay, summary = run(
                BINARY, "test", "shape", "cli", requests(rows), directory=cli_directory(rows)
            )
            self.assertEqual(replay, original)
            self.assertEqual(summary["errorsByAction"], {"malformed": 1})
            self.assertEqual(summary["callsByAction"], {"context": 1, "malformed": 1})

    def test_editor_reuses_delta_base_across_rejected_import_and_source_edit(self):
        trial = self.trial("shape")
        actions = [
            {"action": "view", "path": MAIN},
            {"action": "view", "path": LIB},
            {"action": "submit"},
            {"action": "edit", "files": scripted_edits("shape", trial.original)},
            {"action": "view", "path": LIB},
            {"action": "submit"},
        ]
        transcript, summary = run(BINARY, "test", "shape", "editor", list(map(wire, actions)))
        rows = [json.loads(row) for row in transcript.splitlines()]
        cached = json.loads(rows[4]["text"])["view"]
        self.assertEqual(cached["patch"], [])
        self.assertEqual(cached["base"], cached["handle"])
        refreshed = json.loads(rows[10]["text"])["view"]
        self.assertNotEqual(refreshed["handle"], cached["handle"])
        self.assertEqual(summary["views"]["warm:fallback"], 1)
        self.assertEqual([score["passed"] for score in summary["attempts"]], [False, True])
        self.assertEqual(summary["backendCalls"]["run:judge"], 48)
        self.assertEqual(summary["callsByAction"]["submit"], 2)
        self.assertEqual(sum(summary["tokensByAction"].values()), summary["warmExchangeTokens"])


if __name__ == "__main__":
    BINARY = Path(sys.argv.pop(1)).resolve()
    unittest.main()
