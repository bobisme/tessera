//! Admission of the helpers whose names spell a key, on both backends.
use super::*;
use crate::native_ssa::{
    Terminator, clif, llvm,
    storage::StorageProblem,
    tests::{end, one, plain},
};
use descriptor::{Child, Lane, Row};

/// A module with one call of `callee`, with this layout and a value for every
/// other parameter.
fn calling(
    name: &str,
    (signature, contract): (Signature, Contract),
    layout: (&str, i64),
) -> (Module, Contracts) {
    let mut module = Module::default();
    let mut contracts = Contracts::default();
    let params = signature.params.clone();
    let modes = contract.params.clone();
    let callee = module.declare(name, signature).unwrap();
    contracts.insert(callee, contract);
    let entry = Signature {
        params: params.clone(),
        results: vec![Type::I64],
        effects: WRITES.iter().copied().collect(),
        can_fail: false,
    };
    let entry = module.declare("entry", entry).unwrap();
    let own = Contract {
        params: modes,
        results: vec![ResultMode::Scalar],
    };
    contracts.insert(entry, own);
    module
        .define(entry, plain(), |b| {
            let block = b.entry();
            let mut args = b.params(block)?.to_vec();
            args[1] = one(b, block, Op::Text(layout.0.into()))?;
            args[2] = one(b, block, Op::Const(Constant::I64(layout.1)))?;
            let row = b.emit(block, Op::Call(callee, args), plain())?[0];
            end(b, block, Terminator::Return(vec![row]))
        })
        .unwrap();
    (module, contracts)
}

/// Whether both backends accept the module, and the symbols that they use.
fn emits(module: &Module) -> bool {
    let verified = module.verify().unwrap();
    let admitted = admitted(verified);
    let object = clif::emit(verified, &admitted);
    let text = llvm::emit(verified, &admitted);
    assert_eq!(object.is_ok(), text.is_ok());
    if let Ok(text) = &text {
        assert_eq!(
            text.matches("declare i32 @nc_rows_find_key_v1(").count(),
            1,
            "{text}"
        );
        assert!(!text.contains("_key_t"), "{text}");
    }
    text.is_ok()
}

fn layout(lanes: &[Lane], key: usize) -> (String, i64) {
    // Another row comes first, so that the entry is not zero.
    let first = Row {
        lanes: vec![Lane::Word; 3],
        key: 3,
    };
    let lanes = lanes.to_vec();
    let (text, entries) = descriptor::encode(&mut [first, Row { lanes, key }]).unwrap();
    (text, entries[1] as i64)
}

fn find(key: &str) -> (String, (Signature, Contract)) {
    (
        format!("nc_rows_find_key_{key}_v1"),
        Keyed::Find.spec(key).unwrap(),
    )
}

#[test]
fn a_name_is_admitted_only_with_the_key_of_its_layout() {
    let rows = Lane::Rows(false, Child::Small(1));
    let lanes = [
        Lane::Text,
        Lane::Word,
        Lane::Bytes,
        Lane::Span,
        rows,
        Lane::Word,
    ];
    let emits_for = |key: &str, (text, entry): (String, i64)| {
        let (name, spec) = find(key);
        emits(&calling(&name, spec, (&text, entry)).0)
    };
    for (key, count) in [
        ("t", 1),
        ("tw", 2),
        ("twb", 3),
        ("twbs", 4),
        ("twbsr", 5),
        ("twbsrw", 6),
    ] {
        assert!(emits_for(key, layout(&lanes, count)), "{key}");
        for other in (1..=6).filter(|&other| other != count) {
            assert!(!emits_for(key, layout(&lanes, other)), "{key} {other}");
        }
    }
    // Two lanes that changed places in one of the two alone.
    assert!(!emits_for("wt", layout(&lanes, 2)));
    let swapped = [Lane::Word, Lane::Text];
    assert!(!emits_for("tw", layout(&swapped, 2)));
    assert!(emits_for("wt", layout(&swapped, 2)));
    // The entry of another row, and offsets that are no entry.
    let (text, _) = layout(&lanes, 2);
    for entry in [0, 1, -1, 4096, i64::MAX] {
        assert!(!emits_for("tw", (text.clone(), entry)), "{entry}");
    }
    assert!(!emits_for("tw", (String::new(), 0)));
}

/// A layout that is known only when the program runs.
#[test]
fn a_computed_layout_is_refused() {
    let (name, spec) = find("tw");
    let (text, entry) = layout(&[Lane::Text, Lane::Word], 2);
    let (mut module, _) = calling(&name, spec, (&text, entry));
    assert!(emits(&module));
    let body = module.functions[1].body.as_mut().unwrap();
    let params = body.blocks[0].params.clone();
    let instructions = &mut body.blocks[0].instructions;
    let Op::Call(_, args) = &mut instructions.last_mut().unwrap().op else {
        unreachable!()
    };
    let constant = std::mem::replace(&mut args[2], params[2]);
    assert!(!emits(&module));
    let body = module.functions[1].body.as_mut().unwrap();
    let Op::Call(_, args) = &mut body.blocks[0].instructions.last_mut().unwrap().op else {
        unreachable!()
    };
    (args[1], args[2]) = (params[1], constant);
    assert!(!emits(&module));
}

#[test]
fn names_follow_a_closed_grammar() {
    let (text, entry) = layout(&[Lane::Text, Lane::Word], 2);
    let spec = || Keyed::Find.spec("tw").unwrap();
    for name in [
        "nc_rows_find_key_v1",
        "nc_rows_find_key__v1",
        "nc_rows_find_key_tx_v1",
        "nc_rows_find_key_t w_v1",
        "nc_rows_find_key_TW_v1",
        "nc_rows_find_key_tw_v2",
        "nc_rows_find_key_t_w_v1",
        "nc_rows_find_keytw_v1",
        "nc_rows_seek_key_tw_v1",
        "nc_rows_place_key_tw_v1",
    ] {
        assert!(!emits(&calling(name, spec(), (&text, entry)).0), "{name}");
    }
    assert!(emits(
        &calling("nc_rows_find_key_tw_v1", spec(), (&text, entry)).0
    ));
    // Lanes of floats and failures have no letter.
    for lane in [Lane::F32, Lane::F64, Lane::Error] {
        let lanes = vec![Lane::Text, lane];
        assert_eq!(descriptor::spell(&Row { lanes, key: 2 }), None);
    }
    for key in ["", "x", "tf"] {
        assert!(Keyed::Find.spec(key).is_none(), "{key}");
    }
    // A row has fewer than 2^14 words.
    assert!(Keyed::Find.spec(&"w".repeat((1 << 14) - 1)).is_some());
    assert!(Keyed::Find.spec(&"w".repeat(1 << 14)).is_none());
    assert!(Keyed::Find.spec(&"t".repeat(1 << 13)).is_none());
}

/// Each part of the signature, and the loans.
#[test]
fn signatures_and_loans_are_exact() {
    let (text, entry) = layout(&[Lane::Text, Lane::Word], 2);
    for helper in Keyed::ALL {
        let (signature, contract) = helper.spec("tw").unwrap();
        let changes: [fn(&mut Signature); 6] = [
            |s| s.params[4] = Type::BOOL,
            |s| s.params.swap(3, 4),
            |s| s.params.push(Type::I64),
            |s| s.results.push(Type::BOOL),
            |s| {
                s.effects = [Effect::WriteMemory].into();
            },
            |s| s.can_fail = true,
        ];
        let name = format!("{}_tw_v1", helper.stem());
        let admits = |signature: Signature| {
            let mut module = Module::default();
            module.declare(&*name, signature).unwrap();
            !admitted(module.verify().unwrap()).is_empty()
        };
        assert!(admits(signature.clone()));
        for change in changes {
            let mut other = signature.clone();
            change(&mut other);
            assert!(!admits(other));
        }
        let mut module = Module::default();
        let id = module.declare(&*name, signature).unwrap();
        let verify = |contract: Contract| {
            let contracts = Contracts::from([(id, contract)]);
            let result = module.verify().unwrap().verify_storage(&contracts);
            result.map(|_| ()).map_err(|error| error.kind)
        };
        assert_eq!(verify(contract.clone()), Ok(()));
        let mut taken = contract.clone();
        taken.params[0] = if matches!(helper, Keyed::Find | Keyed::Seek) {
            Param::Release(Owner::Unique)
        } else {
            Param::Read
        };
        let refused = verify(taken).unwrap_err();
        assert!(matches!(refused, StorageProblem::InvalidContract(why) if why.contains("key")));
    }
    let (name, spec) = find("tw");
    let (module, contracts) = calling(&name, spec, (&text, entry));
    module.verify().unwrap().verify_storage(&contracts).unwrap();
}
