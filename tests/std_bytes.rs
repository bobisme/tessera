use std::{path::PathBuf, process::Command};
use tessera::modules::{EffectBindings, EffectGrants, Linked, Project, VirtualProvider};

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(format!("bytes-{name}.tes"))
}

fn program(name: &str) -> Linked {
    Project::load(fixture(name)).unwrap().link().unwrap()
}

fn run(program: &Linked, input: &str) -> String {
    let grants = EffectGrants::default();
    let mut provider = VirtualProvider::default();
    let mut bindings = EffectBindings::new(&mut provider, &grants, &grants, &grants);
    program
        .scalar_plan()
        .unwrap()
        .run(input, false, &mut bindings)
        .unwrap()
        .0
}

#[test]
fn length_prefixed_payload_search_is_confined_to_its_span() {
    let plan = program("cursor");
    for (input, expected) in [
        (
            "[[0,3,10,20,10,20],[10,20]]",
            "Ok(⟨span: ⟨start: 2 ∥ end: 5⟩ ∥ body: [10, 20, 10] ∥ found: Some(0)⟩)",
        ),
        (
            "[[0,3,10,20,30,40],[30,40]]",
            "Ok(⟨span: ⟨start: 2 ∥ end: 5⟩ ∥ body: [10, 20, 30] ∥ found: None⟩)",
        ),
        (
            "[[0,3,10,20,30],[20]]",
            "Ok(⟨span: ⟨start: 2 ∥ end: 5⟩ ∥ body: [10, 20, 30] ∥ found: Some(1)⟩)",
        ),
        (
            "[[0,0],[]]",
            "Ok(⟨span: ⟨start: 2 ∥ end: 2⟩ ∥ body: [] ∥ found: Some(0)⟩)",
        ),
        ("[[0],[]]", "Err(Truncated(2, 1))"),
        ("[[0,3,10,20],[]]", "Err(Truncated(3, 2))"),
    ] {
        assert_eq!(run(&plan, input), format!("⟨result: {expected}⟩"));
    }
}

#[test]
fn nested_views_use_relative_offsets_and_preserve_source_spans() {
    let plan = program("view");
    let expected = |result| format!("⟨result: {result}⟩");
    assert_eq!(
        run(&plan, "[[0,1,2,3],1,3,1]"),
        expected("Ok(⟨span: ⟨start: 2 ∥ end: 3⟩ ∥ data: [2] ∥ at: 1 ∥ left: 1⟩)"),
    );
    assert_eq!(
        run(&plan, "[[0,1,2,3],3,3,0]"),
        expected("Ok(⟨span: ⟨start: 4 ∥ end: 4⟩ ∥ data: [] ∥ at: 0 ∥ left: 0⟩)"),
    );
    for input in [
        "[[0],-1,0,0]",
        "[[0],1,0,0]",
        "[[0],0,9223372036854775807,0]",
        "[[0],0,0,-1]",
        "[[],0,0,0]",
    ] {
        assert_eq!(run(&plan, input), expected("Err(InvalidRange())"));
    }
    assert_eq!(
        run(&plan, "[[0],0,0,9223372036854775807]"),
        expected("Err(Truncated(9223372036854775807, 0))"),
    );
}

#[test]
fn typed_reads_cover_endian_order_sign_and_width_boundaries() {
    let plan = program("endian");
    for bytes in [
        [0xff, 0xee, 0xdd, 0xcc, 0xbb, 0xaa, 0x22, 0x80],
        [0x80, 0, 0, 0, 0, 0, 0, 0],
        [0, 0, 0, 0, 0, 0, 0, 0x80],
        [0x7f, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff],
        [0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x7f],
        [0xff; 8],
    ] {
        let two = bytes[..2].try_into().unwrap();
        let four = bytes[..4].try_into().unwrap();
        assert_eq!(
            run(&plan, &format!("[{bytes:?}]")),
            format!(
                "⟨result: Ok(⟨byte: {} ∥ signed: {} ∥ u16le: {} ∥ u16be: {} ∥ i16le: {} ∥ i16be: {} ∥ u32le: {} ∥ u32be: {} ∥ i32le: {} ∥ i32be: {} ∥ i64le: {} ∥ i64be: {} ∥ at: 8 ∥ left: 0⟩)⟩",
                bytes[0],
                bytes[0] as i8,
                u16::from_le_bytes(two),
                u16::from_be_bytes(two),
                i16::from_le_bytes(two),
                i16::from_be_bytes(two),
                u32::from_le_bytes(four),
                u32::from_be_bytes(four),
                i32::from_le_bytes(four),
                i32::from_be_bytes(four),
                i64::from_le_bytes(bytes),
                i64::from_be_bytes(bytes),
            ),
        );
    }
    for (input, expected) in [
        ("[[]]", "Err(Truncated(1, 0))"),
        ("[[1,2]]", "Err(Truncated(4, 2))"),
        ("[[1,2,3,4,5,6,7]]", "Err(Truncated(8, 7))"),
    ] {
        assert_eq!(run(&plan, input), format!("⟨result: {expected}⟩"));
    }
}

#[test]
fn builders_are_bounded_and_old_snapshots_can_fork() {
    let plan = program("builder");
    for (input, expected) in [
        ("[3,[1],[2,3],[4,5]]", "Ok(([], [1], [1, 2, 3], [1, 4, 5]))"),
        ("[0,[],[],[]]", "Ok(([], [], [], []))"),
        ("[9223372036854775807,[],[],[8]]", "Ok(([], [], [], [8]))"),
        ("[2,[1],[2,3],[]]", "Err(CapacityExceeded())"),
        ("[2,[1],[2],[3,4]]", "Err(CapacityExceeded())"),
        ("[-1,[],[],[]]", "Err(InvalidCapacity())"),
    ] {
        assert_eq!(run(&plan, input), format!("⟨result: {expected}⟩"));
    }
}

#[test]
fn incremental_utf8_matches_valid_text_at_every_split() {
    let plan = program("utf8");
    let text = "aé€🙂e\u{301}";
    for split in 0..=text.len() {
        let safe_split = (0..=split)
            .rev()
            .find(|&i| text.is_char_boundary(i))
            .unwrap();
        let (left, right) = text.as_bytes().split_at(split);
        assert_eq!(
            run(&plan, &format!("[{}, {left:?}, {right:?}]", text.len())),
            format!(
                "⟨result: Ok(({:?}, {:?}))⟩",
                &text[..safe_split],
                &text[safe_split..]
            ),
            "input split at byte {split}",
        );
    }
}

#[test]
fn incremental_utf8_distinguishes_invalid_truncated_and_capacity_errors() {
    let plan = program("utf8");
    for (input, expected) in [
        ("[0,[],[]]", "Ok((\"\", \"\"))"),
        ("[8,[97,226],[130]]", "Err(TruncatedUtf8(1))"),
        ("[8,[97,226,130],[]]", "Err(TruncatedUtf8(1))"),
        ("[8,[97,226],[255]]", "Err(InvalidUtf8(1))"),
        ("[8,[97,195],[169,255]]", "Err(InvalidUtf8(3))"),
        ("[8,[97],[237,160,128]]", "Err(InvalidUtf8(1))"),
        ("[8,[97],[192,175]]", "Err(InvalidUtf8(1))"),
        ("[1,[226],[255]]", "Err(CapacityExceeded())"),
        ("[-1,[],[]]", "Err(InvalidCapacity())"),
    ] {
        assert_eq!(run(&plan, input), format!("⟨result: {expected}⟩"));
    }
}

#[test]
fn incremental_utf8_carries_partial_scalars_across_multiple_feeds() {
    let plan = program("utf8-drip");
    for (input, expected) in [
        (
            "[6,[[97],[240],[],[159],[153],[],[130],[98]]]",
            "Ok([97, 240, 159, 153, 130, 98])",
        ),
        ("[6,[[97],[240],[],[159],[153]]]", "Err(TruncatedUtf8(1))"),
        (
            "[6,[[97],[240],[],[159],[153],[255]]]",
            "Err(InvalidUtf8(1))",
        ),
    ] {
        assert_eq!(run(&plan, input), format!("⟨result: {expected}⟩"));
    }
}

#[test]
fn byte_storage_internals_are_not_exported() {
    for (name, diagnostic) in [
        ("private-view", "private name 'ByteView'"),
        ("private-primitive", "unknown name 'byteFind'"),
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_tessera"))
            .arg("type")
            .arg(fixture(name))
            .output()
            .unwrap();
        assert!(!output.status.success());
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert!(stderr.contains(diagnostic), "{stderr}");
    }
}
