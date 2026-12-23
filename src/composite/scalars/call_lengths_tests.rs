//! When the table of lengths is made, and what happens if it is wrong.
use super::super::lengths::{TABLES, WRONG};
use crate::{FailureClass, modules::Project};
use std::path::Path;

/// Check each definition as `check` does. Returns how many compiled, and how
/// many tables of lengths that took.
fn tables(project: &Project) -> [usize; 2] {
    let before = TABLES.get();
    let mut compiled = 0;
    for (file, resolved) in project.check_order() {
        for def in &resolved.module.definitions {
            if let Ok(linked) = project.link_definition(file, def) {
                compiled += usize::from(linked.scalar_plan().is_ok());
            }
        }
    }
    [compiled, TABLES.get() - before]
}

#[test]
fn only_a_name_for_an_unknown_length_makes_a_table() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let tstat = Project::load_package(root.join("examples/packages/tstat")).unwrap();
    let [compiled, made] = tables(&tstat);
    assert!(compiled > 20, "{compiled}");
    assert_eq!(made, 0);

    let dir = tempfile::tempdir().unwrap();
    for (extents, expected) in [("n", 1), ("_", 0), ("2", 0)] {
        let entry = dir.path().join("entry.tes");
        let helper = format!("label(a) : Vec Int {extents} → String ← f\"{{sum(a)}}\"\n");
        let source = helper + "main(a, s) : Vec Int _ × String → String ← label(a)\n";
        std::fs::write(&entry, source).unwrap();
        let project = Project::load(&entry).unwrap();
        let before = TABLES.get();
        project.link().unwrap().scalar_plan().unwrap();
        assert_eq!(TABLES.get() - before, expected, "{extents}");
    }
}

/// Only a debug build has this comparison, and tests are debug builds.
#[test]
#[cfg(debug_assertions)]
fn run_finds_a_wrong_table() {
    let dir = tempfile::tempdir().unwrap();
    let entry = dir.path().join("entry.tes");
    let body = "main(a, s) : Vec Int n × String → (Int, String) ← (over((a, filter(x ↦ x > 1, a)), 1), s)\n";
    let source =
        format!("over(p, k) : (Vec Int n, Vec Int n) × Int → Int ← length(p.0) + k\n{body}");
    std::fs::write(&entry, source).unwrap();
    let linked = Project::load(&entry).unwrap().link().unwrap();
    let refusal = linked.scalar_plan().err().unwrap();
    assert!(refusal.contains("are not known to be equal"), "{refusal}");

    WRONG.set(true);
    let program = linked.composite_program_with_failure();
    WRONG.set(false);
    let program = program.unwrap();
    let (output, _) = program.run_scalars("[[2,3],\"x\"]", false).unwrap();
    assert_eq!(output, "⟨result: (3, \"x\")⟩");
    let failure = program.run_scalars("[[1,2],\"x\"]", false).unwrap_err();
    assert_eq!(failure.class, FailureClass::Diagnostic);
    let expected = "internal error in the Tessera compiler, not in this program: it took the lengths 1 and 2 in a call as equal";
    assert!(failure.message.contains(expected), "{failure:?}");
}
