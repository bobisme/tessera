import Lean
import StableTop

open Lean

-- Only these closed data constructors may be quoted from a graph request.
deriving instance ToExpr for StableTop.Graph.Producer
deriving instance ToExpr for StableTop.Graph.Node
deriving instance ToExpr for StableTop.Graph.Value
deriving instance ToExpr for StableTop.Graph.Selection.Domain
deriving instance ToExpr for StableTop.Graph.Selection.Goal
deriving instance ToExpr for StableTop.Graph.Report.Goal

namespace Direct
open StableTop.Graph StableTop.Graph.Selection

def producer : Json → Except String Producer
  | .str "sort" => pure .sort
  | .str "rev" => pure .rev
  | .str "pos" => pure .pos
  | .bool d => pure (.keys d)
  | _ => throw "invalid producer"

def node : Json → Except String StableTop.Graph.Node
  | .arr #[.str "full", p, i] => return .full (← producer p) (← i.getNat?)
  | .arr #[.str "limit", p, i, k] => return .limit (← producer p) (← i.getNat?) (← k.getNat?)
  | .arr #[.str "take", i, k] => return .take (← i.getNat?) (← k.getNat?)
  | .arr #[.str "op", t, i, j] => return .op (← t.getNat?) (← i.getNat?) (← j.getNat?)
  | _ => throw "invalid node"

def label (s : String) := s.toUTF8.data.toList.map UInt8.toNat

def field : Json → Except String (List Nat × Nat)
  | .arr #[.str s, i] => return (label s, ← i.getNat?)
  | _ => throw "invalid field"

def bound : Json → Except String (Domain × Nat)
  | .arr #[.str "input", k] => return (.input, ← k.getNat?)
  | .arr #[.str "positives", k] => return (.positives, ← k.getNat?)
  | .arr #[.str "distinct", k] => return (.distinct, ← k.getNat?)
  | _ => throw "invalid bound"

def goal : Json → Except String (List Nat × Nat × StableTop.Graph.Selection.Goal)
  | .arr #[.str s, k, .str "frequency", .bool d] => return (label s, ← k.getNat?, .frequency d)
  | .arr #[.str s, k, .str "pick", .bool f, .bool l, .bool d] =>
    return (label s, ← k.getNat?, .pick f l d)
  | _ => throw "invalid goal"

def metric : Json → Except String (List Nat × StableTop.Graph.Report.Goal)
  | .arr #[.str s, .str op] => do
    let g : StableTop.Graph.Report.Goal ← match op with
      | "count" => pure .count
      | "sum" => pure .sum
      | "product" => pure .product
      | "energy" => pure .energy
      | "distance" => pure .distance
      | "mean" => pure .mean
      | "variance" => pure .variance
      | _ => throw "invalid report formula"
    return (label s, g)
  | _ => throw "invalid report goal"

def quoteList {α : Type} [ToExpr α] (read : Json → Except String α) (j : Json) :
    Except String Expr := do
  return toExpr (← (← j.getArr?).toList.mapM read)

def addProof (env : Environment) (name : Name) (type value : Expr) : Except String Environment :=
  let decl := Declaration.thmDecl { name, type, value, levelParams := [] }
  (env.addDeclCore 200000000 1024 decl none).mapError fun _ => s!"kernel rejected {name}"

-- The expected proposition and proof are constructed separately. rfl has
-- type true = true, forcing kernel reduction of each concrete checker.
def replay (env : Environment) (data : Array Json) : Except String Environment := do
  let pair := data.size == 7 && data[6]! == .str "pair"
  let report := data.size == 6 && data[5]! == .str "report"
  let quantile := data.size == 6 && data[5]! == .str "quantile"
  unless data.size == 3 || data.size == 5 || pair || report || quantile do throw "invalid graph request"
  let out ← quoteList field data[0]!
  let xs ← quoteList node data[1]!
  let ys ← quoteList node data[2]!
  let ops := mkBVar 1
  let store := mkBVar 0
  let runOn := mkApp4 (mkConst ``StableTop.Graph.run) ops out (toExpr 1) store
  let eq := mkApp3 (mkConst ``Eq [.one]) (toTypeExpr (Option Record))
    (mkApp runOn xs) (mkApp runOn ys)
  let bind (ctor : Name → BinderInfo → Expr → Expr → Expr) (body : Expr) :=
    ctor `ops .default (mkConst ``Ops) (ctor `store .default (mkConst ``Store) body)
  let refl := mkApp2 (mkConst ``Eq.refl [.one]) (mkConst ``Bool) (toExpr true)
  if pair then
    let other ← quoteList field data[3]!
    let us ← quoteList node data[4]!
    let vs ← quoteList node data[5]!
    let rhs := mkApp5 (mkConst ``StableTop.Graph.run) ops other (toExpr 1) store vs
    let target := mkApp3 (mkConst ``Eq [.one]) (toTypeExpr (Option Record)) (mkApp runOn ys) rhs
    let proof := mkAppN (mkConst ``StableTop.Graph.Pair.checked)
      #[out, other, xs, ys, us, vs, ops, store, refl, refl, refl]
    return ← addProof env `tesseraProof0 (bind mkForall target) (bind mkLambda proof)
  let proof := mkApp6 (mkConst ``StableTop.Graph.checked) xs ys out ops store refl
  let checked ← addProof env `tesseraProof0 (bind mkForall eq) (bind mkLambda proof)
  if data.size == 3 then return checked
  if quantile then
    let .arr #[num,den] := data[3]! | throw "invalid fraction"
    let p := toExpr (← num.getNat?)
    let q := toExpr (← den.getNat?)
    let u := toExpr (← data[4]!.getBool?)
    let spec := mkApp5 (mkConst ``Quantile.Certified) p q u out ys
    let result := mkApp6 (mkConst ``Quantile.certified) p q u out ys refl
    return ← addProof checked `tesseraProof1 spec result
  if report then
    let n := toExpr (← data[3]!.getNat?)
    let gs ← quoteList metric data[4]!
    let spec := mkApp4 (mkConst ``Report.Certified) n gs out ys
    let result := mkApp7 (mkConst ``Report.certified) out xs ys gs n (mkConst `tesseraProof0) refl
    return ← addProof checked `tesseraProof1 spec result
  let bs ← quoteList bound data[3]!
  let gs ← quoteList goal data[4]!
  let spec := mkApp4 (mkConst ``Certified) bs gs out ys
  let result := mkApp7 (mkConst ``certified) xs out bs gs ys (mkConst `tesseraProof0) refl
  addProof checked `tesseraProof1 spec result

end Direct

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
    let request := Json.parse line
    let direct := match request with | .ok (.arr _) => true | _ => false
    let pair := match request with | .ok (.arr a) => a.size == 7 && a[6]! == .str "pair" | _ => false
    let batch ← match request with
      | .ok (.str source) => Except.ok <$> processBatch source env opts cache
      | .ok (.arr data) => pure <| (Direct.replay env data).map fun e => (e, {}, cache, 0, 0)
      | _ => pure (.error "invalid worker request")
    let .ok (checked, messages, next, hits, total) := batch
      | do
        let diagnostic := match batch with | .error msg => msg | _ => "invalid request"
        output.putStrLn (Json.mkObj [("ok",toJson false), ("diagnostics",toJson [diagnostic]),
          ("pairRejected", toJson (pair && diagnostic == "kernel rejected tesseraProof0"))]).compress
        output.flush
        continue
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
      ("pair", toJson pair),
      ("report", toJson (match request with | .ok (.arr a) => a.size == 6 && a[5]! == Json.str "report" | _ => false)),
      ("quantile", toJson (match request with | .ok (.arr a) => a.size == 6 && a[5]! == Json.str "quantile" | _ => false)),
      ("rules", Json.mkObj rules), ("direct", toJson direct),
      ("reused", toJson hits), ("branches", toJson total),
      ("diagnostics", toJson diagnostics)]).compress
    output.flush
