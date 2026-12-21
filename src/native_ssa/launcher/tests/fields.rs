use super::*;

/// Replace the trailing `FLDS` section with `fields` (or remove it).
fn with_fields(bytes: &[u8], fields: Option<(u32, &[(&str, u32)])>) -> Vec<u8> {
    let at = bytes
        .windows(array_wire::FIELDS.len())
        .rposition(|w| w == array_wire::FIELDS)
        .unwrap();
    let mut out = bytes[..at].to_vec();
    if let Some((count, fields)) = fields {
        out.extend_from_slice(array_wire::FIELDS);
        out.extend_from_slice(&count.to_le_bytes());
        for (name, slot) in fields {
            out.extend_from_slice(&(name.len() as u32).to_le_bytes());
            out.extend_from_slice(name.as_bytes());
            out.extend_from_slice(&slot.to_le_bytes());
        }
    }
    out
}

#[test]
fn flat_record_fields_are_strict_source_ordered_metadata() {
    let dir = tempfile::tempdir().unwrap();
    let entry = dir.path().join("record.tes");
    fs::write(
        &entry,
        include_str!("../../../../tests/fixtures/backends/record.tes"),
    )
    .unwrap();
    let linked = Project::load(&entry).unwrap().link().unwrap();
    linked
        .with_native_launcher(false, true, |module, launcher, barriers| {
            let bytes = &launcher.bytes;
            let program = array_wire::Array::decode(bytes).unwrap();
            // Source field order, not construction order; the header
            // repeats the first field.
            assert_eq!(program.fields, [("size", 2), ("total", 1)]);
            assert_eq!((program.label, program.result), ("size", 2));
            let mut explanation = String::new();
            launcher
                .explain(module, false, barriers, &mut explanation)
                .unwrap();
            assert!(
                explanation.contains(
                    "publish fields after success in source order: size=slot2, total=slot1"
                ),
                "{explanation}"
            );
            let ok = with_fields(bytes, Some((2, &[("size", 2), ("total", 1)])));
            assert_eq!(&ok, bytes);
            for (why, malformed) in [
                ("one field", with_fields(bytes, Some((1, &[("size", 2)])))),
                (
                    "too many fields",
                    with_fields(
                        bytes,
                        Some((
                            array_wire::MAX_FIELDS as u32 + 1,
                            &[("size", 2), ("total", 1)],
                        )),
                    ),
                ),
                (
                    "duplicate name",
                    with_fields(bytes, Some((2, &[("size", 2), ("size", 1)]))),
                ),
                (
                    "empty name",
                    with_fields(bytes, Some((2, &[("size", 2), ("", 1)]))),
                ),
                (
                    "slot out of range",
                    with_fields(bytes, Some((2, &[("size", 2), ("total", 3)]))),
                ),
                (
                    "header mismatch",
                    with_fields(bytes, Some((2, &[("total", 1), ("size", 2)]))),
                ),
                (
                    "count exceeds entries",
                    with_fields(bytes, Some((3, &[("size", 2), ("total", 1)]))),
                ),
                ("truncated", bytes[..bytes.len() - 1].to_vec()),
                ("trailing", [bytes.as_slice(), &[0]].concat()),
                (
                    "repeated section",
                    [bytes.as_slice(), &bytes[with_fields(bytes, None).len()..]].concat(),
                ),
            ] {
                assert!(array_wire::Array::decode(&malformed).is_none(), "{why}");
            }
            // Without the section the same bytes are the single-result form.
            let single = with_fields(bytes, None);
            let single = array_wire::Array::decode(&single).unwrap();
            assert_eq!(single.fields, [("size", 2)]);
        })
        .unwrap();
}

#[test]
fn fused_regions_keep_published_fields_materialized() {
    let dir = tempfile::tempdir().unwrap();
    let entry = dir.path().join("fields.tes");
    fs::write(
        &entry,
        "main(a) : Vec Int n → ⟨x: Vec Int n ∥ s: Int⟩ ←\n  b ← (a + a) * a\n  ⟨x: b ∥ s: sum (b + a)⟩\n",
    )
    .unwrap();
    let linked = Project::load(&entry).unwrap().link().unwrap();
    linked
        .with_native_launcher(true, false, |_, launcher, _| {
            let bytes = &launcher.bytes;
            let program = array_wire::Array::decode(bytes).unwrap();
            assert_eq!(program.fields, [("x", 2), ("s", 4)]);
            let regions = program
                .fusions
                .iter()
                .map(|region| (region.start, region.end))
                .collect::<Vec<_>>();
            assert_eq!(regions, [(0, 2), (2, 4)]);
            // Slots 1 and 3 live only inside fused kernels; a field there
            // has no materialized value and must not decode.
            for slot in [1, 3] {
                let inside = with_fields(bytes, Some((2, &[("x", 2), ("s", slot)])));
                assert!(array_wire::Array::decode(&inside).is_none(), "slot {slot}");
            }
            // A fusion-only program still decodes, so the section is
            // optional and must follow the fusion section.
            let fields_at = bytes
                .windows(4)
                .rposition(|w| w == array_wire::FIELDS)
                .unwrap();
            let fusion_at = bytes
                .windows(4)
                .rposition(|w| w == array_wire::FUSION)
                .unwrap();
            assert!(fusion_at < fields_at);
            let swapped = [
                &bytes[..fusion_at],
                &bytes[fields_at..],
                &bytes[fusion_at..fields_at],
            ]
            .concat();
            assert!(array_wire::Array::decode(&swapped).is_none());
        })
        .unwrap();
}
