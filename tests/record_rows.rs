#[path = "support/builds.rs"]
mod builds;

use std::{fs, path::Path, process::Command};
use tessera::composite::Program;

const EXAMPLE: &str = include_str!("../examples/record-update.tes");

fn cli(dir: &Path, args: &[&str]) -> Result<String, String> {
    let output = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap();
    if output.status.success() {
        Ok(String::from_utf8(output.stdout).unwrap())
    } else {
        Err(String::from_utf8(output.stderr).unwrap())
    }
}

#[test]
fn specializes_rows_at_each_call_and_builds_the_same_cpu_result() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("main.tes"), EXAMPLE).unwrap();
    fs::write(dir.path().join("input"), "10\n").unwrap();
    let interpreted = cli(dir.path(), &["run", "main.tes", "input"]).unwrap();
    assert_eq!(
        interpreted.trim(),
        "⟨sale: ⟨price: 11 ∥ label: \"sale\"⟩, quote: ⟨active: true ∥ price: 13⟩⟩"
    );
    for backend in builds::backends() {
        cli(
            dir.path(),
            &["build", "--backend", backend, "main.tes", "-o", backend],
        )
        .unwrap();
        let output = Command::new(dir.path().join(backend))
            .stdin(fs::File::open(dir.path().join("input")).unwrap())
            .output()
            .unwrap();
        assert!(output.status.success(), "{:?}", output.stderr);
        assert_eq!(String::from_utf8(output.stdout).unwrap(), interpreted);
    }
}

#[test]
fn preserves_dense_and_text_fields_of_a_runtime_record() {
    let row = "⟨matrix: Matrix F32 _ _ ∥ price: Int ∥ mask: Vec Bool _ ∥ counts: Vec Int _ ∥ label: String⟩";
    let source = format!(
        "main : {row} → {row}\n\
         bump(r) ← ⟨r ∥ price: r.price + 1⟩\n\
         main(r) ← bump(r)"
    );
    let input =
        r#"[{"matrix":[[1,2]],"price":7,"mask":[true,false],"counts":[4,8],"label":"old"}]"#;
    assert_eq!(
        Program::parse(&source)
            .unwrap()
            .run_scalars(input, false)
            .unwrap()
            .0,
        "⟨result: ⟨matrix: [[1, 2]] ∥ price: 8 ∥ mask: [true, false] ∥ counts: [4, 8] ∥ label: \"old\"⟩⟩"
    );
}

#[test]
fn checks_a_replacement_with_unknown_extents_before_returning_the_row() {
    let source = "\
main : ⟨cells: Vec Int 2 ∥ label: String⟩ × Vec Int _ → ⟨cells: Vec Int 2 ∥ label: String⟩
main(row, cells) ← ⟨row ∥ cells: cells⟩
";
    let program = Program::parse(source).unwrap();
    let failure = program
        .run_scalars(r#"[{"cells":[0,0],"label":"same"},[1]]"#, false)
        .unwrap_err();
    assert!(
        failure.message.contains("field cells: shape [1]"),
        "{failure}"
    );
    assert_eq!(
        program
            .run_scalars(r#"[{"cells":[0,0],"label":"same"},[1,2]]"#, false)
            .unwrap()
            .0,
        "⟨result: ⟨cells: [1, 2] ∥ label: \"same\"⟩⟩"
    );
}

#[test]
fn selects_scalar_lowering_for_a_dense_entry_calling_a_row_helper() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("rows.tes"),
        "pub bump(row) ← ⟨row ∥ count: row.count + 1⟩\n",
    )
    .unwrap();
    fs::write(
        dir.path().join("main.tes"),
        "\
use rows (bump)
main(xs: Vec Int 2) → Vec Int 2 ←
  row ← bump(⟨count: 0 ∥ items: xs⟩)
  row.items
",
    )
    .unwrap();
    fs::write(dir.path().join("input"), "[[3,5]]\n").unwrap();
    assert_eq!(
        cli(dir.path(), &["run", "main.tes", "input"])
            .unwrap()
            .trim(),
        "⟨result: [3, 5]⟩"
    );
}

#[test]
fn checks_replacements_and_preserves_base_and_evaluation_order() {
    let source = "\
main : Int → (Int, Int, Int)
main(x) ←
  base ← ⟨price: x ∥ count: toInt(toI64(x) + 1)⟩
  updated ← ⟨base ∥ count: base.count + 1 ∥ price: base.price + 2⟩
  (base.price, updated.price, updated.count)
";
    let program = Program::parse(source).unwrap();
    assert_eq!(
        program.run_scalars("10", false).unwrap().0,
        "⟨result: (10, 12, 12)⟩"
    );
    let strict = source.replace("base.count + 1", "quotient(1, 0)");
    let failure = Program::parse(&strict)
        .unwrap()
        .run_scalars("9223372036854775807", false)
        .unwrap_err();
    assert_eq!(failure.declaration.unwrap().line, 3);
    assert!(failure.message.contains("overflow"), "{}", failure.message);

    for (source, expected) in [
        (
            "main : Int → Int\nmain(price) ← ⟨⟨listed: price⟩ ∥ price: price + 1⟩.listed".to_owned(),
            "record update has no field price",
        ),
        (
            "main : Int → Int\nmain(price) ← ⟨⟨price: price⟩ ∥ price: price + 1 ∥ price: price + 2⟩.price".to_owned(),
            "duplicate field price",
        ),
        (
            source.replace("base.price + 2", "true"),
            "record update field price expects Int, got Bool",
        ),
    ] {
        let error = Program::parse(&source).err().unwrap();
        assert!(error.contains(expected), "{error}");
    }
}

#[test]
fn imported_row_helpers_preserve_opaque_fields_and_private_boundaries() {
    let dir = tempfile::tempdir().unwrap();
    let library = "\
pub opaque type Receipt ← HiddenReceipt(⟨price: Int⟩)
pub make(x: Int) → Receipt ← HiddenReceipt(⟨price: x⟩)
pub read(r: Receipt) → Int ← match r
  HiddenReceipt(data) → data.price
increment(x) ← x + 1
pub bump(row) ← ⟨row ∥ price: increment(row.price)⟩
";
    fs::write(dir.path().join("receipts.tes"), library).unwrap();
    fs::write(dir.path().join("input"), "10\n").unwrap();
    let caller = "\
use receipts (make, read, bump)
main(x: Int) → (Int, Int) ←
  after ← bump(⟨receipt: make(x) ∥ price: x⟩)
  (read(after.receipt), after.price)
";
    let file = dir.path().join("main.tes");
    fs::write(&file, caller).unwrap();
    assert_eq!(
        cli(dir.path(), &["run", "main.tes", "input"])
            .unwrap()
            .trim(),
        "⟨result: (10, 11)⟩"
    );
    let interface = cli(dir.path(), &["exports", "receipts.tes", "--expanded"]).unwrap();
    assert!(!interface.contains("HiddenReceipt"), "{interface}");
    assert!(!interface.contains("increment"), "{interface}");

    fs::write(
        &file,
        "use receipts (make)\nmain(x: Int) → Int ← ⟨make(x) ∥ price: x⟩.price\n",
    )
    .unwrap();
    let error = cli(dir.path(), &["type", "main.tes"]).unwrap_err();
    assert!(
        error.contains("record update requires a structural record"),
        "{error}"
    );
    assert!(!error.contains("HiddenReceipt"), "{error}");

    fs::write(
        &file,
        caller.replace("make, read, bump", "make, read, bump, increment"),
    )
    .unwrap();
    let error = cli(dir.path(), &["type", "main.tes"]).unwrap_err();
    assert!(error.contains("private name 'increment'"), "{error}");
}
