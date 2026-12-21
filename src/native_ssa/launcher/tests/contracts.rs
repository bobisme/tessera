use super::*;

/// Offset of a trailing section tag.
fn section(bytes: &[u8], tag: &[u8; 4]) -> usize {
    bytes.windows(4).rposition(|w| w == tag).unwrap()
}

/// Skip one encoded diagnostic (six length-prefixed strings).
fn skip_diagnostic(bytes: &[u8], mut at: usize) -> usize {
    for _ in 0..6 {
        at += 4 + u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap()) as usize;
    }
    at
}

fn with(bytes: &[u8], at: usize, value: &[u8]) -> Vec<u8> {
    let mut bytes = bytes.to_vec();
    bytes[at..at + value.len()].copy_from_slice(value);
    bytes
}

#[test]
fn contract_metadata_decodes_in_order_and_rejects_corruption() {
    let entry = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/contract.tes");
    let linked = Project::load(&entry).unwrap().link().unwrap();
    linked
        .with_native_array_launcher(|_, launcher| {
            let bytes = &launcher.bytes;
            let program = array_wire::Array::decode(bytes).unwrap();
            let clauses = program
                .contracts
                .iter()
                .map(|clause| (clause.ensures, clause.slot, clause.diagnostic.operation))
                .collect::<Vec<_>>();
            assert_eq!(
                clauses,
                [
                    (false, 0, "requires"),
                    (false, 0, "requires"),
                    (true, 2, "ensures"),
                    (true, 2, "ensures"),
                    (true, 2, "ensures"),
                ]
            );
            assert!(
                program
                    .contracts
                    .iter()
                    .all(|clause| clause.evaluation.is_none())
            );
            let stages = program
                .boundaries
                .iter()
                .filter_map(|boundary| boundary.stage.as_ref().map(|stage| stage.action))
                .collect::<Vec<_>>();
            assert!(matches!(
                stages.as_slice(),
                [array_wire::Action::Sort, array_wire::Action::Take]
            ));
            assert_eq!(array_wire::Action::Sort as u8, 17);
            // Sort and take views are outside the verified reuse model.
            assert!(matches!(
                reuse::plan(&program),
                Err(reuse::Refusal::Unsupported)
            ));
            // CTRS, count, then: kind, slot, rule tag, parameter,
            // diagnostic, evaluation marker.
            let first = section(bytes, array_wire::CONTRACTS) + 8;
            let marker = skip_diagnostic(bytes, first + 1 + 4 + 1 + 8);
            let mut promise = first;
            for _ in 0..2 {
                promise = skip_diagnostic(bytes, promise + 14) + 1;
            }
            assert_eq!((bytes[first], bytes[promise], bytes[marker]), (0, 1, 0));
            for (why, malformed) in [
                ("truncated", bytes[..bytes.len() - 1].to_vec()),
                ("trailing", [bytes.as_slice(), &[0]].concat()),
                ("no clauses", with(bytes, first - 4, &[0; 4])),
                ("excess count", with(bytes, first - 4, &6u32.to_le_bytes())),
                ("unknown kind", with(bytes, first, &[2])),
                ("requires off input", with(bytes, first + 1, &[2])),
                ("unpublished promise", with(bytes, promise + 1, &[1])),
                ("promise out of range", with(bytes, promise + 1, &[9])),
                ("evaluated precondition", with(bytes, marker, &[1])),
                (
                    "repeated section",
                    [bytes.as_slice(), &bytes[first - 8..]].concat(),
                ),
            ] {
                assert!(array_wire::Array::decode(&malformed).is_none(), "{why}");
            }
            let bare = array_wire::Array::decode(&bytes[..first - 8]).unwrap();
            assert!(bare.contracts.is_empty());
        })
        .unwrap();
}

#[test]
fn trailing_sections_are_ordered_and_promised_slots_stay_published() {
    let dir = tempfile::tempdir().unwrap();
    let entry = dir.path().join("record.tes");
    fs::write(
        &entry,
        "pub main(input)\n  spec\n    ensures result.s positive\n    ensures result.x distinct\n  ←\n    b ← (input + input) * input\n    ⟨x: b ∥ s: sum (b + input)⟩\n",
    )
    .unwrap();
    let linked = Project::load(&entry).unwrap().link().unwrap();
    linked
        .with_native_launcher(true, false, |_, launcher, _| {
            let bytes = &launcher.bytes;
            let program = array_wire::Array::decode(bytes).unwrap();
            assert_eq!(program.fields, [("x", 2), ("s", 4)]);
            // Declaration order, independent of field order.
            let slots = program
                .contracts
                .iter()
                .map(|clause| clause.slot)
                .collect::<Vec<_>>();
            assert_eq!(slots, [4, 2]);
            assert_eq!(program.fusions.len(), 2);
            let fuse = section(bytes, array_wire::FUSION);
            let fields = section(bytes, array_wire::FIELDS);
            let contracts = section(bytes, array_wire::CONTRACTS);
            assert!(fuse < fields && fields < contracts);
            let head = &bytes[..fuse];
            let [a, b, c] = [
                &bytes[fuse..fields],
                &bytes[fields..contracts],
                &bytes[contracts..],
            ];
            for order in [[a, c, b], [b, a, c], [b, c, a], [c, a, b], [c, b, a]] {
                let moved = [&[head][..], &order[..]].concat().concat();
                assert_eq!(moved.len(), bytes.len());
                assert!(array_wire::Array::decode(&moved).is_none());
            }
            // Fusion metadata is optional before both later sections, but a
            // promise on `s` needs `s` published.
            assert!(array_wire::Array::decode(&[head, b, c].concat()).is_some());
            assert!(array_wire::Array::decode(&[head, a, c].concat()).is_none());
            // Slots 1 and 3 exist only inside fused kernels.
            for slot in [1u32, 3] {
                let hidden = with(bytes, contracts + 8 + 1, &slot.to_le_bytes());
                assert!(array_wire::Array::decode(&hidden).is_none(), "slot {slot}");
            }
        })
        .unwrap();
}

#[test]
fn reuse_never_overwrites_a_promised_slot() {
    let dir = tempfile::tempdir().unwrap();
    let entry = dir.path().join("reuse.tes");
    fs::write(
        &entry,
        "pub main(input)\n  spec\n    ensures result positive\n  ← ((input + input) + input) + input\n",
    )
    .unwrap();
    let linked = Project::load(&entry).unwrap().link().unwrap();
    linked
        .with_native_array_launcher(|_, launcher| {
            let mut program = array_wire::Array::decode(&launcher.bytes).unwrap();
            let plan = reuse::plan(&program).unwrap();
            assert_eq!(plan.candidates, [None, None, Some(1), None]);
            // Were slot 1 promised, neither the planner nor the independent
            // verifier would allow its buffer to be consumed.
            program.contracts[0].slot = 1;
            assert_eq!(
                reuse::verify(&program, &plan),
                Err(reuse::Refusal::InvalidReuse)
            );
            let plan = reuse::plan(&program).unwrap();
            assert!(!plan.candidates.contains(&Some(1)));
            program.contracts[0].slot = 99;
            assert!(matches!(
                reuse::plan(&program),
                Err(reuse::Refusal::InvalidSchedule)
            ));
        })
        .unwrap();
}
