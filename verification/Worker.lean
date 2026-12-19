import Lean

open Lean

-- Local experiment: accept only trusted generated Lean source from the driver.
-- Each JSON string is one independent command batch. Never carry declarations
-- or diagnostics from a previous request into the next one.
def main : IO Unit := do
  initSearchPath (← findSysroot)
  unsafe enableInitializersExecution
  let opts := ({} : Options).setBool `warningAsError true
  let env ← importModules #[{ module := `StableTop }] opts (loadExts := true)
  let rules := [`StableTop.correct, `StableTop.smallest_correct,
    `StableTop.reverse_correct, `StableTop.positive_correct, `StableTop.selection_contract]
  let dependencies ← rules.mapM fun name => do
    unless env.contains name do throw (IO.userError s!"missing theorem {name}")
    let (axioms, _) ← (collectAxioms name : CoreM (Array Name)).toIO
      { fileName := "StableTop.lean", fileMap := default } { env }
    pure (name.toString, toJson (axioms.map (·.toString)))
  let input ← IO.getStdin
  let output ← IO.getStdout
  output.putStrLn "ready"
  output.flush
  repeat
    let line ← input.getLine
    if line.isEmpty then break
    let .ok (.str source) := Json.parse line
      | throw (IO.userError "expected a JSON string")
    let (checked, messages) ← Elab.process source env opts
    -- Composed proofs have no single imported theorem. Inspect each
    -- generated declaration in the temporary environment of this batch.
    let mut rules := dependencies
    let mut i := 0
    unless messages.hasErrors do
      while checked.contains (Name.mkSimple s!"tesseraProof{i}") do
        let name := Name.mkSimple s!"tesseraProof{i}"
        let (axioms, _) ← (collectAxioms name : CoreM (Array Name)).toIO
          { fileName := "Generated.lean", fileMap := default } { env := checked }
        rules := (name.toString, toJson (axioms.map (·.toString))) :: rules
        i := i + 1
    let diagnostics ← messages.toList.mapM (·.toString)
    output.putStrLn (Json.mkObj [("ok", toJson (!messages.hasErrors)), ("version", toJson Lean.versionString),
      ("rules", Json.mkObj rules),
      ("diagnostics", toJson diagnostics)]).compress
    output.flush
