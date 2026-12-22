use super::*;

/// Replace the 32-bit word at `at`.
fn with_word(bytes: &[u8], at: usize, word: usize) -> Vec<u8> {
    let mut out = bytes.to_vec();
    out[at..at + 4].copy_from_slice(&(word as u32).to_le_bytes());
    out
}

#[test]
fn map_intervals_are_strictly_nested_metadata() {
    let dir = tempfile::tempdir().unwrap();
    let entry = dir.path().join("maps.tes");
    let source = "f(x) : Matrix Int m n → Matrix Int m n ← mapRows(r ↦ map(a ↦ a + 1, r), x)\n";
    fs::write(&entry, source).unwrap();
    let linked = Project::load(&entry).unwrap().link().unwrap();
    linked
        .with_native_launcher(false, true, |module, launcher, barriers| {
            let bytes = &launcher.bytes;
            let program = array_wire::Array::decode(bytes).unwrap();
            let ends: Vec<_> = program
                .boundaries
                .iter()
                .enumerate()
                .filter_map(|(index, boundary)| {
                    let each = boundary.stage.as_ref()?.each.as_ref()?;
                    assert!(each.lifted.is_some() && each.empty.is_some());
                    Some((index, each.end))
                })
                .collect();
            assert_eq!(ends, [(0, 5), (1, 4)]);
            let mut explanation = String::new();
            launcher
                .explain(module, false, barriers, &mut explanation)
                .unwrap();
            assert!(
                explanation.contains("each source-slot=0 body-stages=1..5 blocks=lifted"),
                "{explanation}"
            );
            // Each `Each` stage is its tag, source slot, operand count and end.
            let mut found = vec![];
            for (start, end) in ends {
                let mut stage = vec![array_wire::Action::Each as u8];
                stage.extend((start as u32).to_le_bytes());
                stage.push(1);
                stage.extend((end as u32).to_le_bytes());
                let at = bytes
                    .windows(stage.len())
                    .position(|window| window == stage)
                    .unwrap();
                found.push(at + 6);
                assert!(array_wire::Array::decode(&with_word(bytes, at + 6, end)).is_some());
                for (why, other) in [("empty", start), ("open", 4 + 5 - end), ("past", 99)] {
                    let malformed = with_word(bytes, at + 6, other);
                    assert!(array_wire::Array::decode(&malformed).is_none(), "{why}");
                }
            }
            for (at, end) in [(found[0], 4), (found[1], 5)] {
                assert!(array_wire::Array::decode(&with_word(bytes, at, end)).is_none());
            }
        })
        .unwrap();
}
