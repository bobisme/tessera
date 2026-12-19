-- Test-only: compare the propositions themselves, independently of timing
-- and of the two proof paths' reported axiom dependencies.
import Worker

open Lean

run_cmd do
  let env ← getEnv
  let opts := ({} : Options).setBool `warningAsError true
  let .ok (.arr cases) := Json.parse (← IO.FS.readFile "cases.json")
    | throwError "missing replay cases"
  for test in cases do
    let .arr #[.arr data, .str source, .bool expected] := test
      | throwError "invalid comparison"
    let .ok direct := Direct.replay env data
      | throwError "kernel rejected comparison data"
    let (exported, msgs) ← Elab.process source env opts
    if msgs.hasErrors then throwError "invalid Lean export"
    let mut same := true
    for name in [`tesseraProof0, `tesseraProof1] do
      match direct.find? name, exported.find? name with
      | some (.thmInfo a), some (.thmInfo b) =>
        let .ok equal := Kernel.isDefEq env {} a.type b.type
          | throwError "kernel comparison failed"
        same := same && equal
      | none, none =>
        unless name == `tesseraProof1 && (data.size == 3 || data.size == 7) do
          throwError "missing theorem"
      | _, _ => throwError "different theorem sets"
    unless same == expected do throwError "unexpected proposition comparison: {source}"
