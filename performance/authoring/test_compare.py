"""Regression checks using retained agent logs and labeled scripted controls."""

from contextlib import redirect_stdout
import io
import json
import os
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import matched
from compare import compare, describe_trial

BINARY = Path(os.environ.get("TESSERA_BIN", "target/debug/tessera")).resolve()
LOGS = sorted(Path(__file__).with_name("agent-trials").glob("trial-*.jsonl"))


class ComparisonTests(unittest.TestCase):
    def test_retained_agent_matrix_reports_missing_human_inputs(self):
        report = compare(BINARY, [], list(reversed(LOGS)), 2903)
        self.assertEqual(report["missingInputs"], ["human"])
        cells = report["cells"]
        self.assertEqual(len(cells), 8)
        self.assertTrue(all(cell["missingInputs"] == ["human"] for cell in cells))
        self.assertTrue(all(cell["human"]["starts"] == 0 for cell in cells))
        self.assertTrue(all(cell["agent"]["firstSubmissionPasses"] == 1 for cell in cells))
        trials = [cell["agent"]["trials"][0] for cell in cells]
        self.assertEqual([trial["totalVisibleTokens"] for trial in trials],
                         [409, 2682, 2652, 2684, 410, 2616, 2586, 2595])
        self.assertEqual(trials[0]["errorsByAction"], {"malformed": 1})
        self.assertEqual(trials[0]["tokens"], {"context": 163, "request": 153, "reply": 93})
        self.assertEqual(trials[0]["calls"], trials[0]["replies"])
        self.assertEqual(trials[0]["finalSourceTokens"], 64)

    def test_unrepresented_cells_and_wrong_cohort(self):
        report = compare(BINARY, [], [LOGS[0]], 2903)
        self.assertEqual(report["cells"][1]["missingInputs"], ["human", "agent"])
        with self.assertRaisesRegex(ValueError, "expected human trial, got 'agent'"):
            compare(BINARY, [LOGS[0]], [], 2903)
        with self.assertRaisesRegex(ValueError, "duplicate input log"):
            compare(BINARY, [], [LOGS[0], LOGS[0]], 2903)

    def test_rejects_mismatched_and_truncated_logs(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "altered.jsonl"
            for field, value, message in (
                ("snapshot", "wrong", "snapshot mismatch"),
                ("judgeSeed", 2904, "judge seed or tokenizer mismatch"),
                ("tokenizer", "wrong", "judge seed or tokenizer mismatch"),
                ("task", "direction", "transcript mismatch"),
                ("arm", "graph", "transcript mismatch"),
                ("repairActions", 1, "transcript mismatch"),
                ("totalVisibleTokens", 1, "transcript mismatch"),
            ):
                with self.subTest(field=field):
                    lines = LOGS[0].read_text(encoding="utf-8").splitlines()
                    footer = json.loads(lines[-1])
                    target = footer if field in footer else footer["metadata"]
                    target[field] = value
                    path.write_text("\n".join([*lines[:-1], matched.wire(footer)]) + "\n",
                                    encoding="utf-8")
                    with self.assertRaisesRegex(ValueError, message):
                        compare(BINARY, [], [path], 2903)
            path.write_text("\n".join(lines[:-1]) + "\n", encoding="utf-8")
            with self.assertRaisesRegex(ValueError, "missing trial footer"):
                compare(BINARY, [], [path], 2903)

    def test_scripted_controls_distinguish_partial_budgets_and_repairs(self):
        submit = '{"action":"submit"}\n'
        for requests, repair, end, first_pass in (
            ("", None, "early-eof", None),
            (submit, None, "early-eof", False),
            (submit * matched.MAX_SUBMISSIONS, None, "submission-limit", False),
            ('{"action":"source"}\n' * matched.MAX_ACTIONS, None, "action-limit", None),
            ("", True, "passed", False),
        ):
            with self.subTest(end=end, first_pass=first_pass):
                log = io.StringIO()
                with redirect_stdout(io.StringIO()), patch("sys.stdin", io.StringIO(requests)):
                    matched.run(BINARY, log, "glyph", "quota", 2903, "scripted-control", repair)
                summary = json.loads(log.getvalue().splitlines()[-1])["metadata"]
                trial = describe_trial("scripted-control", summary)
                self.assertEqual(trial["end"], end)
                self.assertIs(trial["partial"], end == "early-eof")
                self.assertIs(trial["firstPass"], first_pass)
                if repair:
                    self.assertEqual(trial["resubmissions"], 1)
                    self.assertEqual(trial["repairActions"], 2)
                    self.assertEqual(trial["navigation"], {"source": 1})
                    self.assertGreater(trial["attempts"][0]["caseFailures"], 0)
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "scripted-control.jsonl"
            path.write_text(log.getvalue(), encoding="utf-8")
            with self.assertRaisesRegex(ValueError, "got 'scripted-control'"):
                compare(BINARY, [], [path], 2903)


if __name__ == "__main__":
    unittest.main()
