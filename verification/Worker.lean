import Lean

open Lean

-- Only compiler-generated batches. Retain closed theorem terms, never a
-- request's environment. Keys include the entire generated branch source.
abbrev Branches := Std.HashMap String TheoremVal

def processBatch (source : String) (base : Environment) (opts : Options) (cache : Branches) :
    IO (Environment × MessageLog × Branches × Nat × Nat) := do
  if !source.startsWith "-- tessera:branch " then
    let (checked, msgs) ← Elab.process source base opts
    return (checked, msgs, cache, 0, 0)
  let [blocks, link] := source.splitOn "-- tessera:link\n"
    | throw (IO.userError "missing graph link")
  let mut env := base
  let mut next := cache
  let mut hits := 0
  let parts := (blocks.splitOn "-- tessera:branch ").drop 1
  for block in parts do
    let name := Name.mkSimple ((block.splitOn "\n").headD "")
    let thm ← if let some thm := cache[block]? then do
      hits := hits + 1
      pure thm
    else do
      -- No dependencies on other requests or sibling branches.
      let (checked, msgs) ← Elab.process ("-- " ++ block) base opts
      if msgs.hasErrors then return (base, msgs, cache, 0, 0)
      let some (.thmInfo thm) := checked.find? name
        | throw (IO.userError "missing selection theorem")
      if next.size >= 128 then next := {}
      next := next.insert block thm
      pure thm
    -- Replay through the kernel even on hits. No cached axiom declarations,
    -- syntax, attributes or local helper definitions enter the link proof.
    let .ok extended := env.addDeclCore 200000000 1024 (.thmDecl thm) none
      | throw (IO.userError "selection theorem failed kernel replay")
    env := extended
  let (checked, msgs) ← Elab.process link env opts
  return (checked, msgs, next, hits, parts.length)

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
  let mut cache : Branches := {}
  repeat
    let line ← input.getLine
    if line.isEmpty then break
    let .ok (.str source) := Json.parse line
      | throw (IO.userError "expected a JSON string")
    let (checked, messages, next, hits, total) ← processBatch source env opts cache
    -- Composed proofs have no single imported theorem. Inspect each
    -- generated declaration in the temporary environment of this batch.
    let mut rules := dependencies
    let mut i := 0
    unless messages.hasErrors do
      cache := next
      while checked.contains (Name.mkSimple s!"tesseraProof{i}") do
        let name := Name.mkSimple s!"tesseraProof{i}"
        let (axioms, _) ← (collectAxioms name : CoreM (Array Name)).toIO
          { fileName := "Generated.lean", fileMap := default } { env := checked }
        rules := (name.toString, toJson (axioms.map (·.toString))) :: rules
        i := i + 1
    let diagnostics ← messages.toList.mapM (·.toString)
    output.putStrLn (Json.mkObj [("ok", toJson (!messages.hasErrors)), ("version", toJson Lean.versionString),
      ("rules", Json.mkObj rules), ("reused", toJson hits), ("branches", toJson total),
      ("diagnostics", toJson diagnostics)]).compress
    output.flush
