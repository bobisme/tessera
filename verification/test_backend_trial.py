"""Exercise trial bookkeeping without installing either prover."""

from contextlib import redirect_stdout
import io
import json
from pathlib import Path
import runpy
import tempfile
import unittest


trial = runpy.run_path(str(Path(__file__).with_name("22_backend_trial.py")))


class TrialControls(unittest.TestCase):
    def test_native_source_controls(self):
        status = trial["source_status"]
        positive = dict(name="day1", valid=True, dependencies={"first": [], "second": []})
        negative = dict(name="day1.cutoff", valid=False)
        info = dict(outcome="complete", authority=True, theorems=2, axioms=0, sorryDeclarations=0)
        row = dict(code=0, result=info)
        self.assertEqual(status(positive, row, set()), "accepted declarations")
        self.assertEqual(status(negative, row, set()), "negative exited zero")
        for change in (dict(authority=False), dict(theorems=1), dict(axioms=1),
                       dict(sorryDeclarations=1)):
            incomplete = dict(code=0, result={**info, **change})
            self.assertEqual(status(positive, incomplete, set()), "incomplete evidence")
        refused = dict(code=1, result=dict(outcome="elaboration", authority=False))
        self.assertEqual(status(negative, refused, set()), "inconclusive")
        self.assertEqual(status(negative, refused, {"day1"}), "elaboration refused; inspect")
        timeout = dict(code=None, result={})
        self.assertEqual(status(negative, timeout, {"day1"}), "inconclusive")

    def test_axiom_dependencies(self):
        deps = trial["dependencies"](
            "'trialProof0' does not depend on any axioms\n"
            "'trialProof1' depends on axioms: [propext, unexpected]\n"
        )
        self.assertEqual(deps, {"trialProof0": [], "trialProof1": ["propext", "unexpected"]})
        self.assertFalse(set(deps["trialProof1"]) <= trial["ALLOWED"])

    def test_incomplete_or_quarantined_trial_is_not_full_coverage(self):
        status = json.dumps(dict(outcome="complete", authority=True, policy="release",
                                 scope="closed-module-set-declarations", modulesChecked=1,
                                 declarationsChecked=1, k2Checked=False, g1Satisfied=False,
                                 extensionsInterpreted=False))
        with tempfile.TemporaryDirectory() as tmp, redirect_stdout(io.StringIO()):
            out = Path(tmp)
            (out / "plans").mkdir()
            (out / "plans/Trial0.olean").touch()
            case = dict(name="identity", valid=True, dependencies={"trialProof0": []})
            (out / "reference.json").write_text(json.dumps([case]))
            row = dict(module="Trial0", checkerPolicy={"skipped": 0}, declarationsChecked=1,
                       agreementGrounds={"body-checked-against-declared-type": 1})

            def check(rows):
                (out / "receipts.jsonl").write_text("".join(json.dumps(r) + "\n" for r in rows))
                return trial["report_kernel"](out, status, 1)

            self.assertTrue(check([row])["allTrialBodiesChecked"])
            for rows in [[], [row, row], [dict(row, checkerPolicy={"skipped": 1})],
                         [dict(row, agreementGrounds={"partial-quarantine": 1})]]:
                with self.subTest(rows=rows), self.assertRaises(RuntimeError):
                    check(rows)


if __name__ == "__main__":
    unittest.main()
