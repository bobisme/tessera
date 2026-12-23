//! Every storage of a finished program must be free, and only element types
//! that could hold their own sequence give up appending in place.
use super::super::items::live;
use crate::{
    composite::scalars::Kind,
    modules::{Capability, EffectBindings, EffectGrants, EffectProvider, Project},
};
use std::{fs, process::Command};

/// Each `case` appends items that hold the sequence they are added to. The
/// last two have no recursive type: one is widened, the other is linear.
const SOURCE: &str = "use std.seq as seq
use std.collections as c
type Direct ← DirectLeaf(Int) | DirectNode(Seq Direct)
type Mapped ← MappedLeaf(Int) | MappedNode(Map String (Seq Mapped))
type Maybe ← MaybeLeaf(Int) | MaybeNode(⟨kids: Seq (Option Maybe)⟩)
type Other ← Down(Seq Outer)
type Outer ← OuterLeaf(Int) | Up(Other)
pub opaque type Rose[a] ← RoseLeaf(Type a) | RoseNode(Seq (Rose[Type a]))
pub opaque type Sealed ← SealedLeaf(Int) | SealedNode(Seq Sealed)
odd(i) : Int → Bool ← i = 3 ∨ i = 7
steps() : () → Seq Int ← [0, 1, 2, 3, 4, 5, 6, 7]
direct(xs, i) : Seq Direct × Int → Seq Direct ← seq.append(xs, [if odd(i) then DirectNode(xs) else DirectLeaf(i)])
named(xs) : Seq Mapped → Map String (Seq Mapped) ← c.mapFromEntries([(\"a\", xs)])
mapped(xs, i) : Seq Mapped × Int → Seq Mapped ← seq.append(xs, [if odd(i) then MappedNode(named(xs)) else MappedLeaf(i)])
maybe(xs, i) : Seq (Option Maybe) × Int → Seq (Option Maybe) ← seq.append(xs, [Some(if odd(i) then MaybeNode(⟨kids: xs⟩) else MaybeLeaf(i))])
outer(xs, i) : Seq Outer × Int → Seq Outer ← seq.append(xs, [if odd(i) then Up(Down(xs)) else OuterLeaf(i)])
rose(xs, i) : Seq Rose[Int] × Int → Seq Rose[Int] ← seq.append(xs, [if odd(i) then RoseNode(xs) else RoseLeaf(i)])
sealed(xs, i) : Seq Sealed × Int → Seq Sealed ← seq.append(xs, [if odd(i) then SealedNode(xs) else SealedLeaf(i)])
linear(xs, i) : Seq (Option Int) × Int → Seq (Option Int) ← seq.append(xs, [Some(i)])
directCount() : () → Int ← length(fold((xs, i) ↦ direct(xs, i), [DirectLeaf(0)], steps()))
mappedCount() : () → Int ← length(fold((xs, i) ↦ mapped(xs, i), [MappedLeaf(0)], steps()))
maybeCount() : () → Int ← length(fold((xs, i) ↦ maybe(xs, i), [Some(MaybeLeaf(0))], steps()))
outerCount() : () → Int ← length(fold((xs, i) ↦ outer(xs, i), [OuterLeaf(0)], steps()))
roseCount() : () → Int ← length(fold((xs, i) ↦ rose(xs, i), [RoseLeaf(0)], steps()))
sealedCount() : () → Int ← length(fold((xs, i) ↦ sealed(xs, i), [SealedLeaf(0)], steps()))
linearCount() : () → Int ← length(fold((xs, i) ↦ linear(xs, i), [Some(0)], steps()))
widened() : () → Int ←
  one ← [None()]
  xs ← seq.append(seq.append(seq.append(one, one), one), one)
  length(seq.append(xs, [Some(xs)])) + length(seq.append(xs, [Some(1)])) - 1
once(which) : Int → Int ←
  if which = 0 then directCount()
  else if which = 1 then mappedCount()
  else if which = 2 then maybeCount()
  else if which = 3 then outerCount()
  else if which = 4 then roseCount()
  else if which = 5 then sealedCount()
  else if which = 6 then linearCount()
  else widened()
main(which) : Int → Int ← iterate(total ↦ total + once(which), 3, 0)
";
const CASES: i64 = 8;

struct Pure;
impl EffectProvider for Pure {
    fn supports(&self, _: Capability) -> bool {
        false
    }
}

fn linked(source: &str) -> crate::modules::Linked {
    let dir = tempfile::tempdir().unwrap();
    let entry = dir.path().join("entry.tes");
    fs::write(&entry, source).unwrap();
    Project::load(&entry).unwrap().link().unwrap()
}

/// The element types that keep their in-place append.
fn growing(source: &str) -> Vec<String> {
    let linked = linked(source);
    let ordered = linked.scalar_plan().unwrap();
    let plan = ordered.scalar_plan();
    let mut kinds: Vec<_> = plan
        .growing
        .keys()
        .map(|&step| match &plan.slots[step + 1] {
            Kind::Seq(item) => item.to_string(),
            other => panic!("{other}"),
        })
        .collect();
    kinds.sort();
    kinds.dedup();
    kinds
}

#[test]
fn an_interpreted_program_frees_every_storage() {
    let linked = linked(SOURCE);
    for case in 0..CASES {
        let before = live::count();
        let mut pure = Pure;
        let grants = EffectGrants::default();
        let mut bindings = EffectBindings::new(&mut pure, &grants, &grants, &grants);
        let output = linked
            .scalar_plan()
            .unwrap()
            .run(&case.to_string(), false, &mut bindings)
            .unwrap();
        assert_eq!(output.0, "⟨result: 27⟩", "case {case}");
        assert_eq!(live::count(), before, "case {case}");
    }
}

#[test]
fn a_stock_program_frees_every_storage() {
    let code = linked(SOURCE)
        .scalar_plan()
        .unwrap()
        .cpu_artifact()
        .unwrap()
        .rust;
    assert_eq!(code.matches("\nfn main() ").count(), 1);
    // Keep the counter, but not the tests that need other crates.
    let counted = code
        .replace("#[cfg(test)]\n        live::", "live::")
        .replace("#[cfg(test)]\npub(crate) mod live", "pub(crate) mod live");
    assert_eq!(
        code.len() - counted.len(),
        4 * "#[cfg(test)]\n".len() + 3 * 8
    );
    let code = counted.replace("\nfn main() ", "\nfn program() ")
        + "\nfn main() { program(); eprintln!(\"live {}\", items::live::count()); }\n";
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("program.rs"), code).unwrap();
    let built = Command::new("rustc")
        .current_dir(root)
        .args(["--edition=2024", "-Awarnings", "program.rs"])
        .output()
        .unwrap();
    let error = String::from_utf8_lossy(&built.stderr);
    assert!(built.status.success(), "{error}");
    for case in 0..CASES {
        fs::write(root.join("input"), case.to_string()).unwrap();
        let output = Command::new(root.join("program"))
            .stdin(fs::File::open(root.join("input")).unwrap())
            .output()
            .unwrap();
        let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).trim().to_owned();
        assert_eq!(text(&output.stdout), "⟨result: 27⟩", "case {case}");
        assert_eq!(text(&output.stderr), "live 0", "case {case}");
    }
}

#[test]
fn only_element_types_that_can_hold_their_sequence_copy() {
    let kinds = growing(SOURCE);
    assert_eq!(
        kinds,
        ["Option (Seq (Option Never))", "Option Int", "Option Never"]
    );
    // Recursive items that cannot reach a sequence of themselves still grow.
    let json = growing(
        "use std.json as json\nmain(s) : String → Bool ← isOk(json.decodeText(s, json.defaults()))\n",
    );
    assert!(
        json.iter().any(|kind| kind.starts_with("(Int, Json@")),
        "{json:?}"
    );
}
