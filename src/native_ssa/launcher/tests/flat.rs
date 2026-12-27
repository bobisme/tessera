use super::*;
use crate::native_ssa::launcher::flat::metadata::{
    Container, Kind, Metadata, Output, RowField, Value,
};

const SOURCE: &str = "use std.seq as seq\nmain(xs, k) : Seq Int × Int → ⟨a: Option (Seq Int) ∥ n: Int ∥ p: (Seq Int, Bool)⟩ ← ⟨a: seq.set(k, 9, xs) ∥ n: xs[k] ∥ p: (slice(0, k, xs), k > 1)⟩\n";

fn metadata(root: &Path, source: &str) -> Vec<u8> {
    let entry = root.join("main.tes");
    fs::write(&entry, source).unwrap();
    let linked = Project::load(entry).unwrap().link().unwrap();
    linked
        .with_native_ssa_launcher(|_, _, launcher| launcher.bytes)
        .unwrap()
}

/// Replace the layout that follows the header and the parameter tags.
fn with_layout(bytes: &[u8], params: usize, old: usize, layout: &[u8]) -> Vec<u8> {
    let at = 8 + 4 + 4 + 1 + params;
    [&bytes[..at], layout, &bytes[at + old..]].concat()
}

fn text(name: &str) -> Vec<u8> {
    [&(name.len() as u32).to_le_bytes(), name.as_bytes()].concat()
}

#[test]
fn structured_layouts_are_strict_metadata() {
    let dir = tempfile::tempdir().unwrap();
    let bytes = metadata(dir.path(), SOURCE);
    let decoded = Metadata::decode(&bytes).unwrap();
    let int = Kind::Scalar(wire::Kind::I64);
    let bool = Kind::Scalar(wire::Kind::Bool);
    assert_eq!(
        decoded.result,
        Output::Record(vec![
            ("a", Value::Option(Box::new(Value::Leaf(Kind::Sequence)))),
            ("n", Value::Leaf(int)),
            (
                "p",
                Value::Tuple(vec![Value::Leaf(Kind::Sequence), Value::Leaf(bool)])
            ),
        ])
    );
    assert_eq!(decoded.result.words(), 7);
    let mut layout = Vec::new();
    decoded.result.encode_layout(&mut layout);
    assert_eq!(with_layout(&bytes, 2, layout.len(), &layout), bytes);
    for end in 0..bytes.len() {
        assert!(Metadata::decode(&bytes[..end]).is_none(), "prefix {end}");
    }
    assert!(Metadata::decode(&[&bytes[..], &[0]].concat()).is_none());

    let record = |fields: &[(&str, &[u8])]| {
        let mut layout = vec![1];
        layout.extend((fields.len() as u32).to_le_bytes());
        for (name, value) in fields {
            layout.extend(text(name));
            layout.extend(*value);
        }
        layout
    };
    let sequence = Kind::Sequence.tag();
    let accepted = |layout: &[u8], old: usize| {
        Metadata::decode(&with_layout(&bytes, 2, old, layout)).is_some()
    };
    assert!(accepted(&record(&[("a", &[sequence])]), layout.len()));
    let many: Vec<_> = (0..65).map(|n| format!("f{n}")).collect();
    let many: Vec<(&str, &[u8])> = many.iter().map(|name| (name.as_str(), &[1][..])).collect();
    assert!(accepted(&record(&many[..64]), layout.len()));
    // Older launchers refuse these, so they need their own package feature.
    assert!(!decoded.needs_text());
    let words = Kind::Rows(Container::Sequence, RowField::String, None);
    let counts = Kind::Rows(Container::Map, RowField::String, Some(RowField::Int));
    for value in [
        &[Kind::STRING.tag()][..],
        &[12, Kind::STRING.tag()],
        &[Kind::Rune.tag()],
        &[words.tag()],
        &[13, 2, 0, 0, 0, 1, counts.tag()],
        &[Kind::Rows(Container::Map, RowField::Int, Some(RowField::Int)).tag()],
        &[Kind::Rows(Container::Set, RowField::Int, None).tag()],
    ] {
        let bytes = with_layout(&bytes, 2, layout.len(), &record(&[("a", value)]));
        let decoded = Metadata::decode(&bytes).unwrap();
        assert!(decoded.needs_text(), "{value:?}");
        let mut again = Vec::new();
        decoded.result.encode_layout(&mut again);
        assert_eq!(again, record(&[("a", value)]));
    }
    assert_eq!(words.stock_name(), "Seq String");
    assert_eq!(counts.stock_name(), "Map String Int");
    for (why, malformed) in [
        ("unknown form", vec![3, sequence]),
        ("a leaf of main", vec![2, sequence]),
        ("an Option of main", vec![2, 21, 12, 22]),
        ("no fields", record(&[])),
        ("too many fields", record(&many)),
        ("empty name", record(&[("", &[sequence])])),
        ("duplicate name", record(&[("a", &[1]), ("a", &[1])])),
        ("unknown leaf", record(&[("a", &[199])])),
        // Rows need a String or Rune field and the fields of their container.
        // Tags of the tables that older launchers read as word spans.
        ("word-span map", record(&[("a", &[8])])),
        ("word-span set", record(&[("a", &[9])])),
        ("flat Int rows", record(&[("a", &[0x41])])),
        ("flat Int pair rows", record(&[("a", &[0x45])])),
        ("rows without a key", record(&[("a", &[0x40])])),
        ("map rows without a value", record(&[("a", &[0x53])])),
        ("set rows with a value", record(&[("a", &[0x67])])),
        ("unknown rows container", record(&[("a", &[0x73])])),
        ("zero leaf", record(&[("a", &[0])])),
        ("tagged leaf", record(&[("a", &[Kind::OptionalInt.tag()])])),
        ("nested layout tag", record(&[("a", &[11])])),
        ("nested option", record(&[("a", &[12, 12, 1])])),
        ("empty tuple", record(&[("a", &[13, 0, 0, 0, 0])])),
        ("nested tuple", record(&[("a", &[13, 1, 0, 0, 0, 13])])),
        ("oversized tuple", {
            let mut value = vec![13];
            value.extend(65_u32.to_le_bytes());
            value.extend([1; 65]);
            record(&[("a", &value)])
        }),
        // Values with a tag of their own have only that encoding.
        ("unnamed leaf", vec![0, sequence]),
        ("unnamed Option Int", vec![0, 12, 1]),
    ] {
        assert!(!accepted(&malformed, layout.len()), "{why}");
    }
    // A layout cannot describe a parameter.
    let mut parameter = bytes.clone();
    parameter[17] = 11;
    assert!(Metadata::decode(&parameter).is_none());
}

/// An array argument holds an extent and the layout of a `Seq`, and nothing
/// else in either place.
#[test]
fn array_arguments_are_strict_metadata() {
    let dir = tempfile::tempdir().unwrap();
    let source =
        "main(b, f, t, s) : Vec Bool n × Vec F64 2 × Vec String _ × String → Int ← length(b)\n";
    let bytes = metadata(dir.path(), source);
    let decoded = Metadata::decode(&bytes).unwrap();
    assert!(decoded.needs_arrays() && decoded.needs_extents());
    let f64 = Kind::Scalar(wire::Kind::F64);
    let items = Value::Collection(Container::Sequence, Value::Leaf(f64).into());
    let words = Kind::Rows(Container::Sequence, RowField::String, None);
    let expected = [
        (Value::Named("n".into()), Value::Leaf(Kind::Mask)),
        (Value::Vector(Some(2)), items),
        (Value::Vector(None), Value::Leaf(words)),
    ];
    for (param, (extent, storage)) in decoded.params.iter().zip(expected) {
        let Value::Typed(_, array) = param else {
            panic!("{param:?}");
        };
        assert_eq!(**array, Value::Array(vec![extent], storage.into()));
        assert_eq!(array.words(), 2);
    }
    for end in 0..bytes.len() {
        assert!(Metadata::decode(&bytes[..end]).is_none(), "prefix {end}");
    }

    let replaced = |from: &[u8], to: &[u8]| {
        let mut found = bytes.windows(from.len()).enumerate();
        let (at, _) = found.find(|(_, window)| *window == from).unwrap();
        let changed = [&bytes[..at], to, &bytes[at + from.len()..]].concat();
        Metadata::decode(&changed).is_some()
    };
    let named = [&[33, 32][..], &text("n")].concat();
    let bools = |storage: u8| {
        replaced(
            &[&named[..], &[31]].concat(),
            &[&named[..], &[storage]].concat(),
        )
    };
    assert!(bools(31));
    assert!(bools(words.tag()));
    let int = Kind::Scalar(wire::Kind::I64).tag();
    for storage in [
        Kind::Sequence.tag(),
        Kind::Pairs.tag(),
        Kind::STRING.tag(),
        int,
        22,
    ] {
        assert!(!bools(storage), "{storage}");
    }
    assert!(
        !replaced(&[&named[..], &[31]].concat(), &[33, 22, 31]),
        "no extent"
    );
    let numbers = [29, 0, f64.tag()];
    assert!(replaced(
        &numbers,
        &[29, 0, Kind::Scalar(wire::Kind::F32).tag()]
    ));
    for other in [
        [29, 1, f64.tag()],
        [29, 0, int],
        [29, 0, Kind::STRING.tag()],
        [29, 0, 22],
    ] {
        assert!(!replaced(&numbers, &other), "{other:?}");
    }
}

/// An array of Ints with bounds has the layout of one item, in arguments only.
/// The lanes are those of the same array without bounds.
#[test]
fn bounded_arrays_are_strict_metadata() {
    let dir = tempfile::tempdir().unwrap();
    let source = "main(v, m, s) : Vec U8 n × Matrix Int[-3..9] _ 2 × String → (Matrix Int[-3..9] _ 2, String) ← (m, s)\n";
    let bytes = metadata(dir.path(), source);
    let decoded = Metadata::decode(&bytes).unwrap();
    assert!(decoded.needs_bounds());
    let item =
        |name: &'static str, min, max| Value::Typed(name.into(), Value::Range(min, max).into());
    let any = || Value::Vector(None);
    let expected = [
        (vec![Value::Named("n".into())], item("U8", 0, 255), 2),
        (
            vec![any(), Value::Vector(Some(2))],
            item("Int[-3..9]", -3, 9),
            4,
        ),
    ];
    for (param, (extents, storage, words)) in decoded.params.iter().zip(expected) {
        let Value::Typed(_, array) = param else {
            panic!("{param:?}");
        };
        assert_eq!(**array, Value::Array(extents, storage.into()));
        assert_eq!(array.words(), words);
    }
    let plain = source.replace("U8", "Int").replace("[-3..9]", "");
    let plain = metadata(dir.path(), &plain);
    assert!(!Metadata::decode(&plain).unwrap().needs_bounds());
    for end in 0..bytes.len() {
        assert!(Metadata::decode(&bytes[..end]).is_none(), "prefix {end}");
    }
    let encoded = |value: &Value<'_>| {
        let mut bytes = Vec::new();
        value.encode(&mut bytes);
        bytes[1..].to_vec()
    };
    let replaced = |from: &Value<'_>, to: &Value<'_>| {
        let (from, to) = (encoded(from), encoded(to));
        let at = bytes.windows(from.len()).position(|w| w == from).unwrap();
        let changed = [&bytes[..at], &to[..], &bytes[at + from.len()..]].concat();
        Metadata::decode(&changed).is_some()
    };
    let argument = |storage: Value<'static>| {
        let array = Value::Array(vec![any(), Value::Vector(Some(2))], storage.into());
        replaced(
            &Value::Array(
                vec![any(), Value::Vector(Some(2))],
                item("Int[-3..9]", -3, 9).into(),
            ),
            &array,
        )
    };
    assert!(argument(item("U8", 0, 255)));
    // The diagnostic needs the name, and only an Int has bounds.
    assert!(!argument(Value::Range(0, 255)));
    assert!(!argument(Value::Typed(
        "Int".into(),
        Value::Leaf(Kind::Scalar(wire::Kind::I64)).into()
    )));
    let ints = Value::Array(vec![any(), any()], Value::Leaf(Kind::Sequence).into());
    let bounded = Value::Array(vec![any(), any()], item("U8", 0, 255).into());
    assert!(replaced(&ints, &ints));
    assert!(!replaced(&ints, &bounded));
}

/// A matrix has two to eight extents and then its cells, also in a result,
/// where no extent is known. The lanes are the cells and a word for each extent.
#[test]
fn matrices_are_strict_metadata() {
    let dir = tempfile::tempdir().unwrap();
    let source = "main(m, w, s) : Matrix Int n 2 × Matrix Bool _ _ × String → (Matrix Int _ 2, String) ← (m, s)\n";
    let bytes = metadata(dir.path(), source);
    let decoded = Metadata::decode(&bytes).unwrap();
    assert!(decoded.needs_shapes() && decoded.needs_extents());
    let Value::Typed(_, first) = &decoded.params[0] else {
        panic!("{:?}", decoded.params);
    };
    let any = || Value::Vector(None);
    let ints = |extents| Value::Array(extents, Value::Leaf(Kind::Sequence).into());
    let named = ints(vec![Value::Named("n".into()), Value::Vector(Some(2))]);
    assert_eq!(**first, named);
    assert_eq!(first.words(), 4);
    let Output::Unnamed(result) = &decoded.result else {
        panic!("{:?}", decoded.result);
    };
    let text = Value::Leaf(Kind::STRING);
    assert_eq!(*result, Value::Tuple(vec![ints(vec![any(), any()]), text]));
    for end in 0..bytes.len() {
        assert!(Metadata::decode(&bytes[..end]).is_none(), "prefix {end}");
    }

    let replaced = |from: &[u8], to: &[u8]| {
        let at = bytes.windows(from.len()).position(|w| w == from).unwrap();
        let changed = [&bytes[..at], to, &bytes[at + from.len()..]].concat();
        Metadata::decode(&changed).is_some()
    };
    let encoded = |value: &Value<'_>| {
        let mut bytes = Vec::new();
        value.encode(&mut bytes);
        bytes[1..].to_vec()
    };
    // The argument, then the first field of the result.
    let bools = |extents| Value::Array(extents, Value::Leaf(Kind::Mask).into());
    let argument = encoded(&bools(vec![any(), any()]));
    let field = encoded(&ints(vec![any(), any()]));
    let of = |rank: usize, cells: Kind| {
        encoded(&Value::Array(
            (0..rank).map(|_| any()).collect(),
            Value::Leaf(cells).into(),
        ))
    };
    for rank in 2..=8 {
        assert!(replaced(&argument, &of(rank, Kind::Mask)), "{rank}");
        assert!(replaced(&argument, &of(rank, Kind::Sequence)), "{rank}");
        assert!(replaced(&field, &of(rank, Kind::Mask)), "{rank}");
    }
    assert!(replaced(&argument, &of(1, Kind::Mask)));
    for (rank, cells) in [
        (0, Kind::Mask),
        (9, Kind::Mask),
        // A vector of Int has a layout of its own.
        (1, Kind::Sequence),
        (2, Kind::STRING),
        (2, Kind::Pairs),
        (2, Kind::Scalar(wire::Kind::I64)),
    ] {
        assert!(!replaced(&argument, &of(rank, cells)), "{rank} {cells:?}");
    }
    // A vector in a result has the layout of a `Seq`, and the program compares
    // the extents of a result.
    assert!(!replaced(&field, &of(1, Kind::Mask)));
    let known = [Value::Vector(Some(2)), Value::Named("n".into())];
    for extent in known {
        assert!(!replaced(&field, &encoded(&ints(vec![any(), extent]))));
    }
}

/// Each expanded call has the sites of its function. The launcher finds what each
/// of them says, although equal ones are stored once.
#[test]
fn equal_sites_are_stored_once() {
    let dir = tempfile::tempdir().unwrap();
    let program = |calls: usize| {
        // `f` is called from one place, in a helper that is expanded each time.
        let calls: Vec<_> = (1..=calls).map(|k| format!("g(a, {k})")).collect();
        let calls = calls.join(" + ");
        format!(
            "main(a) : Seq Int → Int ← {calls}\ng(a, k) ← f(a, k) + 1\nf(a, k) ← quotient(a[k], a[0]) × length([..a, k])\n"
        )
    };
    let entry = dir.path().join("main.tes");
    let mut sizes = Vec::new();
    for calls in [1, 2, 9] {
        fs::write(&entry, program(calls)).unwrap();
        let linked = Project::load(&entry).unwrap().link().unwrap();
        let checked = linked.with_native_ssa_launcher(|module, _, launcher| {
            let decoded = Metadata::decode(&launcher.bytes).unwrap();
            assert_eq!(decoded.site_count(), module.failure_sites.len());
            for (index, site) in module.failure_sites.iter().enumerate() {
                let found = decoded.site(index).unwrap();
                let record: serde_json::Value = serde_json::from_str(found.json).unwrap();
                assert_eq!(record["operation"], site.operation.as_str(), "{index}");
            }
            assert!(decoded.site(module.failure_sites.len()).is_none());
            (
                decoded.site_count(),
                decoded.needs_repeated(),
                launcher.bytes,
            )
        });
        sizes.push(checked.unwrap());
    }
    let [(one, _, small), (_, repeated, _), (many, true, large)] = &sizes[..] else {
        panic!("{:?}", sizes.iter().map(|s| (s.0, s.1)).collect::<Vec<_>>())
    };
    assert!(*repeated && many > &(5 * one), "{one} {many}");
    // Only the sites of `main` itself differ. A whole site has about 300 bytes.
    let more = (large.len() - small.len()) / (many - one);
    assert!(more < 100, "{more} bytes for each site");

    // The place must be that of an earlier site that is whole. No text has this
    // byte, so the last one is such a site.
    let all = |bytes: &[u8]| {
        let decoded = Metadata::decode(bytes)?;
        let sites = (0..decoded.site_count()).map(|at| decoded.site(at).unwrap().json.to_owned());
        Some(sites.collect::<Vec<_>>())
    };
    let right = all(large).unwrap();
    let at = large.iter().rposition(|&byte| byte == metadata_repeated());
    let at = at.unwrap() + 1;
    let place = u32::from_le_bytes(large[at..at + 4].try_into().unwrap());
    let with = |place: u32| all(&[&large[..at], &place.to_le_bytes(), &large[at + 4..]].concat());
    assert_eq!(with(place).unwrap(), right);
    let first = with(0).unwrap();
    let changed = first.iter().zip(&right).filter(|(a, b)| a != b);
    assert_eq!(changed.count(), 1);
    // Not in the middle of one, not itself and nothing behind it.
    let own = (at - 1) as u32;
    for wrong in [1, place + 1, own, large.len() as u32, u32::MAX] {
        assert_eq!(with(wrong), None, "{wrong}");
    }
    for end in large.len() - 200..large.len() {
        assert!(Metadata::decode(&large[..end]).is_none(), "prefix {end}");
    }
}

fn metadata_repeated() -> u8 {
    crate::native_ssa::launcher::flat::metadata::REPEATED
}

/// A site with holes, whichever program has it, needs the longer record.
#[test]
fn holes_are_strict_metadata() {
    let dir = tempfile::tempdir().unwrap();
    let ragged = "main(a, b, s) : Vec Bool _ × Vec Bool _ × String → Int ← length([a, b])\n";
    let bytes = metadata(dir.path(), ragged);
    let decoded = Metadata::decode(&bytes).unwrap();
    let whole = "element \u{1} has shape [\u{1}]; expected [\u{1}]";
    let site = (0..)
        .map_while(|at| decoded.site(at))
        .find(|site| site.message.contains(whole))
        .unwrap();
    assert!(decoded.needs_shapes());
    assert_eq!(
        site.complete(&[2, 1, 3]).unwrap(),
        "element 2 has shape [1]; expected [3]"
    );
    for lanes in [&[][..], &[2], &[2, 1], &[2, 1, 3, 4]] {
        assert!(site.complete(lanes).is_none(), "{lanes:?}");
    }

    let from = text(site.message);
    let at = bytes.windows(from.len()).position(|w| w == from).unwrap();
    let detail = bytes[..at].iter().rposition(|&byte| byte == 9).unwrap();
    let with = |tag: u8, message: &str| {
        let mut changed = bytes[..at].to_vec();
        changed[detail] = tag;
        let changed = [&changed, &text(message)[..], &bytes[at + from.len()..]].concat();
        Metadata::decode(&changed).map(|decoded| decoded.needs_shapes())
    };
    let holes = |count| "\u{1}".repeat(count);
    assert_eq!(with(9, &holes(16)), Some(true));
    assert_eq!(with(9, &holes(17)), None);
    assert_eq!(with(9, "no hole"), None);
    assert_eq!(with(0, "no hole"), Some(false));
    assert_eq!(with(0, whole), None);

    let plain = "main(a, b, s) : Vec Bool 2 × Vec Bool 2 × String → Int ← length([a, b])\n";
    let bytes = metadata(dir.path(), plain);
    assert!(!Metadata::decode(&bytes).unwrap().needs_shapes());
}

/// A trusted kernel never returns these words. The launcher still refuses to
/// publish them, and frees each span it was given at most once.
#[test]
fn malformed_kernel_results_publish_nothing_and_release_once() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let source = "main(k) : Int → ⟨a: Option (Seq Int) ∥ m: Seq (Int, Int) ∥ b: Seq Int⟩ ←\n  xs ← [k, k + 1]\n  ⟨a: if k > 0 then Some(xs) else None() ∥ m: map(x ↦ (x, x + 1), [k]) ∥ b: xs⟩\n";
    let entry = root.join("main.tes");
    fs::write(&entry, source).unwrap();
    let linked = Project::load(entry).unwrap().link().unwrap();
    let (metadata, id) = linked
        .with_native_ssa_launcher(|module, entry, launcher| {
            (launcher.object(module, None).unwrap(), entry.0)
        })
        .unwrap();
    fs::write(root.join("metadata.o"), metadata).unwrap();
    fs::write(
        root.join("kernel.c"),
        format!(
            r#"
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
static void *spans[3];
static int freed[3];
void __real_free(void *);
void __wrap_free(void *p) {{
    for (int i = 0; i < 3; i++) if (p && p == spans[i]) freed[i]++;
    __real_free(p);
}}
__attribute__((destructor)) static void report(void) {{
    fprintf(stderr, "freed %d %d %d\n", freed[0], freed[1], freed[2]);
}}
static uint64_t span(int i, int n) {{
    /* A capacity word, then the items. */
    int64_t *p = calloc(1 + n, 8);
    p[0] = n;
    for (int j = 0; j < n; j++) p[1 + j] = j + 1;
    spans[i] = p;
    return (uint64_t)(p + 1);
}}
int tessera_fn_{id}(const uint64_t *args, uint64_t *out, uint64_t *failure) {{
    int64_t mode = (int64_t)args[0];
    if (mode >= 10) {{
        failure[0] = mode == 13 ? 9999 : 0;
        failure[1] = mode - 10;
        failure[2] = 5;
        failure[3] = 6;
        return 1;
    }}
    out[0] = 1; out[1] = span(0, 2); out[2] = 2;
    out[3] = span(1, 2); out[4] = 2;
    out[5] = span(2, 1); out[6] = 1;
    switch (mode) {{
    case 1: out[0] = 2; break;                    // unknown alternative
    case 2: out[0] = 0; break;                    // payload under None
    case 3: out[5] = out[1]; out[6] = 2; break;   // one owner, two fields
    case 4: out[4] = 1; break;                    // half a pair
    case 5: out[1] += 4; break;                   // misaligned span
    case 6: out[5] = 0; break;                    // null with items
    case 7: out[6] = 0; break;                    // address without items
    case 8: out[2] = UINT64_MAX; break;           // impossible extent
    }}
    return 0;
}}
"#
        ),
    )
    .unwrap();
    let launcher = distribution_launcher(root);
    let executable = root.join("app");
    checked(
        Command::new("cc")
            .current_dir(root)
            .args(["-Wl,--wrap=free", "kernel.c", "metadata.o"])
            .arg(&launcher)
            .arg("-o")
            .arg(&executable),
    );
    let run = |mode: i64| {
        let output = invoke(&mut Command::new(&executable), mode.to_string().as_bytes());
        let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
        (
            output.status.code(),
            text(&output.stdout),
            text(&output.stderr),
        )
    };
    assert_eq!(
        run(0),
        (
            Some(0),
            "⟨a: Some([1, 2]), m: [(1, 2)], b: [1]⟩\n".into(),
            "freed 1 1 1\n".into()
        )
    );
    for (mode, freed) in [
        (1, "1 1 1"),
        (2, "1 1 1"),
        (3, "1 1 0"),
        (4, "1 1 1"),
        (5, "0 1 1"),
        (6, "1 1 0"),
        (7, "1 1 0"),
        (8, "0 1 1"),
    ] {
        let (status, stdout, stderr) = run(mode);
        assert_eq!((status, stdout.as_str()), (Some(1), ""), "{mode}: {stderr}");
        assert!(
            stderr.contains("invalid flat collection result"),
            "{mode}: {stderr}"
        );
        assert!(
            stderr.ends_with(&format!("freed {freed}\n")),
            "{mode}: {stderr}"
        );
    }
    // Site 0 has a static message, so any lane is malformed.
    for (mode, why) in [
        (11, "invalid failure lane"),
        (12, "invalid failure lane"),
        (13, "unknown failure site"),
    ] {
        let (status, stdout, stderr) = run(mode);
        assert_eq!((status, stdout.as_str()), (Some(1), ""), "{mode}: {stderr}");
        assert!(stderr.contains(why), "{mode}: {stderr}");
    }
}

/// A helper can make the text of a failure while the program runs. The launcher
/// shows it as it is, in a message and in JSON, and refuses what is no text.
#[test]
fn a_failure_can_bring_its_text() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let entry = root.join("main.tes");
    fs::write(&entry, "main(xs, k) : Seq Int × Int → Int ← xs[k]\n").unwrap();
    let linked = Project::load(entry).unwrap().link().unwrap();
    let (object, id) = linked
        .with_native_ssa_launcher(|module, entry, mut launcher| {
            let decoded = Metadata::decode(&launcher.bytes).unwrap();
            let site = decoded.site(0).unwrap();
            assert_eq!((site.detail as u8, decoded.site_count()), (1, 1));
            let end = launcher.bytes.len() - site.json.len() - 4 - site.message.len() - 4;
            let mut changed = launcher.bytes[..end].to_vec();
            *changed.last_mut().unwrap() = 11;
            changed.extend([text("main.tes: "), text(site.json)].concat());
            let decoded = Metadata::decode(&changed).unwrap();
            let site = decoded.site(0).unwrap();
            assert_eq!(site.complete(&[0, 0]).unwrap(), "main.tes: ");
            for lanes in [&[][..], &[0], &[0, 1], &[8, u64::MAX], &[0, 0, 0]] {
                assert!(site.complete(lanes).is_none(), "{lanes:?}");
            }
            launcher.bytes = changed;
            (launcher.object(module, None).unwrap(), entry.0)
        })
        .unwrap();
    fs::write(root.join("metadata.o"), object).unwrap();
    let kernel = r#"
#include <stdint.h>
#include <string.h>
static const char *texts[] = {"bad \"(\": \\ caf\xc3\xa9\n\x01.", "", "\xc3", "a\xff"};
int tessera_fn_ID(const uint64_t *args, uint64_t *out, uint64_t *failure) {
    int64_t mode = (int64_t)args[2];
    failure[0] = 0;
    failure[1] = 2;
    failure[2] = mode == 4 ? 0 : (uint64_t)texts[mode];
    failure[3] = mode == 4 ? 3 : strlen(texts[mode]);
    return 1;
}
"#;
    fs::write(root.join("kernel.c"), kernel.replace("ID", &id.to_string())).unwrap();
    let launcher = distribution_launcher(root);
    let executable = root.join("app");
    checked(
        Command::new("cc")
            .current_dir(root)
            .args(["kernel.c", "metadata.o"])
            .arg(&launcher)
            .arg("-o")
            .arg(&executable),
    );
    let run = |mode: usize, args: &[&str]| {
        let input = format!("[[], {mode}]");
        let output = invoke(Command::new(&executable).args(args), input.as_bytes());
        assert_eq!(output.status.code(), Some(1));
        assert!(output.stdout.is_empty());
        String::from_utf8(output.stderr).unwrap()
    };
    let whole = "main.tes: bad \"(\": \\ café\n\u{1}.";
    let shown = run(0, &[]);
    assert!(shown.contains(whole), "{shown:?}");
    let record: serde_json::Value = serde_json::from_str(&run(0, &["--json"])).unwrap();
    assert_eq!(record["message"], whole);
    assert_eq!(record["class"], "bounds");
    assert!(run(1, &[]).contains("main.tes: "));
    for mode in 2..=4 {
        let shown = run(mode, &[]);
        assert!(shown.contains("invalid failure lane"), "{mode}: {shown}");
    }
}

/// The extents of a matrix have to count its cells, and a failure has to fill
/// the record as its site says.
#[test]
fn malformed_matrices_and_records_publish_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let source =
        "main(k, a, b) : Int × Seq Bool × Vec Int _ → Matrix Int _ _ ← [b, [k, length(a)]]\n";
    let entry = root.join("main.tes");
    fs::write(&entry, source).unwrap();
    let linked = Project::load(entry).unwrap().link().unwrap();
    let (metadata, site, id) = linked
        .with_native_ssa_launcher(|module, entry, launcher| {
            let decoded = Metadata::decode(&launcher.bytes).unwrap();
            let site = (0..)
                .map_while(|at| decoded.site(at))
                .position(|site| site.message.contains('\u{1}'));
            (
                launcher.object(module, None).unwrap(),
                site.unwrap(),
                entry.0,
            )
        })
        .unwrap();
    fs::write(root.join("metadata.o"), metadata).unwrap();
    fs::write(
        root.join("kernel.c"),
        format!(
            r#"
#include <stdint.h>
#include <stdlib.h>
int tessera_fn_{id}(const uint64_t *args, uint64_t *out, uint64_t *failure) {{
    int64_t mode = (int64_t)args[0];
    if (mode >= 20) {{
        failure[0] = {site};
        failure[1] = mode == 24 ? UINT64_MAX : mode == 23 ? 17 : mode == 22 ? 4 : mode == 21 ? 2 : 3;
        failure[2] = 2; failure[3] = 5; failure[4] = 6;
        if (mode == 25) failure[17] = 1;
        return 1;
    }}
    /* A capacity word, then six items. */
    int64_t *p = calloc(7, 8);
    p[0] = 6;
    for (int j = 0; j < 6; j++) p[1 + j] = j + 1;
    out[0] = (uint64_t)(p + 1); out[1] = 6; out[2] = 2; out[3] = 3;
    switch (mode) {{
    case 1: out[3] = 2; break;                        // too few cells
    case 2: out[2] = 0; break;                        // no cells
    case 3: out[2] = UINT64_MAX; break;               // a negative extent
    case 4: out[2] = 1ull << 63; out[3] = 2; break;   // a product that wraps
    case 5: out[1] = 0; out[0] = 0; free(p);
            out[2] = 1ull << 40; out[3] = 0; break;   // too many empty rows
    }}
    return 0;
}}
"#
        ),
    )
    .unwrap();
    let launcher = distribution_launcher(root);
    let executable = root.join("app");
    checked(
        Command::new("cc")
            .current_dir(root)
            .args(["kernel.c", "metadata.o"])
            .arg(&launcher)
            .arg("-o")
            .arg(&executable),
    );
    let run = |mode: i64| {
        let input = format!("[{mode},[true],[1]]");
        let output = invoke(&mut Command::new(&executable), input.as_bytes());
        let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
        (
            output.status.code(),
            text(&output.stdout),
            text(&output.stderr),
        )
    };
    let good = "⟨result: [[1, 2, 3], [4, 5, 6]]⟩\n";
    assert_eq!(run(0), (Some(0), good.into(), String::new()));
    let (status, stdout, stderr) = run(20);
    assert_eq!((status, stdout.as_str()), (Some(1), ""), "{stderr}");
    assert!(
        stderr.contains("element 2 has shape [5]; expected [6]"),
        "{stderr}"
    );
    for mode in [1, 2, 3, 4, 5, 21, 22, 23, 24, 25] {
        let (status, stdout, stderr) = run(mode);
        assert_eq!((status, stdout.as_str()), (Some(1), ""), "{mode}: {stderr}");
        let why = if mode < 20 {
            "invalid flat collection result"
        } else {
            "invalid failure lane"
        };
        assert!(stderr.contains(why), "{mode}: {stderr}");
    }
}

/// The same for rows and String leaves, whose blocks describe themselves.
#[test]
fn malformed_rows_publish_nothing_and_release_what_they_describe() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let source = "main(s) : String → ⟨a: Option (Seq String) ∥ m: Map String Int ∥ t: String⟩ ←\n  xs ← [s, \"é\"]\n  ⟨a: if s = \"\" then None() else Some(xs) ∥ m: frequencies(xs) ∥ t: s⟩\n";
    let entry = root.join("main.tes");
    fs::write(&entry, source).unwrap();
    let linked = Project::load(entry).unwrap().link().unwrap();
    let (metadata, id) = linked
        .with_native_ssa_launcher(|module, entry, launcher| {
            (launcher.object(module, None).unwrap(), entry.0)
        })
        .unwrap();
    fs::write(root.join("metadata.o"), metadata).unwrap();
    fs::write(
        root.join("kernel.c"),
        format!(
            r#"
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
static void *owners[5];
static int freed[5];
void __real_free(void *);
void __wrap_free(void *p) {{
    for (int i = 0; i < 5; i++) if (p && p == owners[i]) freed[i]++;
    __real_free(p);
}}
__attribute__((destructor)) static void report(void) {{
    fprintf(stderr, "freed %d%d%d%d%d\n", freed[0], freed[1], freed[2], freed[3], freed[4]);
}}
static uint64_t bytes(int i, const char *text) {{
    char *p = malloc(strlen(text));
    memcpy(p, text, strlen(text));
    owners[i] = p;
    return (uint64_t)p;
}}
/* [schema, arena, used, capacity, rows, waste], one row of (offset, length,
   count), and for a table two index slots. */
static uint64_t *block(int i, uint64_t schema, const char *text, int cells) {{
    uint64_t *p = calloc(6 + cells, 8), *row = p + 6;
    owners[i] = p;
    p[0] = schema; p[1] = bytes(i + 1, text); p[2] = p[3] = strlen(text); p[4] = 1;
    row[1] = strlen(text);
    if (cells == 5) row[2] = 7, row[3] = 1;
    return p;
}}
int tessera_fn_{id}(const uint64_t *args, uint64_t *out, uint64_t *failure) {{
    int mode = args[1] ? *(const char *)args[0] : 0;
    uint64_t *a = block(0, 3, "x\xc3\xa9", 2), *m = block(2, 7 | 1ull << 62, "k", 5);
    out[0] = 1; out[1] = (uint64_t)a; out[2] = 1;
    out[3] = (uint64_t)m; out[4] = 1;
    out[5] = bytes(4, "t"); out[6] = 1;
    switch (mode) {{
    case 'a': out[0] = 2; break;                  // unknown alternative
    case 'b': out[0] = 0; break;                  // payload under None
    case 'c': out[3] = out[1]; out[4] = 1; break; // one owner, two fields
    case 'd': a[0] = 7; break;                    // the schema of another type
    case 'e': a[7] = 4; break;                    // a field past the arena
    case 'f': a[6] = UINT64_MAX; break;           // an offset that wraps
    case 'g': a[2] = 9; break;                    // more bytes than capacity
    case 'h': out[1] += 4; break;                 // misaligned block
    case 'i': out[2] = 0; break;                  // address without rows
    case 'j': out[2] = UINT64_MAX; break;         // impossible extent
    case 'k': out[6] = 0; break;                  // address without bytes
    case 'm': m[0] = 7; break;                    // a table without its index
    case 'n': a[4] = 0; break;                    // more rows than capacity
    case 'l': *(char *)out[5] = (char)0xff; break; // not UTF-8
    }}
    return 0;
}}
"#
        ),
    )
    .unwrap();
    let launcher = distribution_launcher(root);
    let executable = root.join("app");
    checked(
        Command::new("cc")
            .current_dir(root)
            .args(["-Wl,--wrap=free", "kernel.c", "metadata.o"])
            .arg(&launcher)
            .arg("-o")
            .arg(&executable),
    );
    let run = |mode: &str| {
        let output = invoke(
            &mut Command::new(&executable),
            serde_json::json!([mode]).to_string().as_bytes(),
        );
        let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
        (
            output.status.code(),
            text(&output.stdout),
            text(&output.stderr),
        )
    };
    assert_eq!(
        run(""),
        (
            Some(0),
            "⟨a: Some([\"xé\"]), m: Map [(\"k\", 7)], t: \"t\"⟩\n".into(),
            "freed 11111\n".into()
        )
    );
    for (mode, freed) in [
        ("a", "11111"),
        ("b", "11111"),
        ("c", "11001"),
        ("d", "00111"),
        ("e", "11111"),
        ("f", "11111"),
        ("g", "00111"),
        ("h", "00111"),
        ("i", "00111"),
        ("j", "00111"),
        ("k", "11110"),
        ("l", "11111"),
        ("m", "11001"),
        ("n", "00111"),
    ] {
        let (status, stdout, stderr) = run(mode);
        assert_eq!((status, stdout.as_str()), (Some(1), ""), "{mode}: {stderr}");
        assert!(
            stderr.contains("invalid flat collection result"),
            "{mode}: {stderr}"
        );
        assert!(
            stderr.ends_with(&format!("freed {freed}\n")),
            "{mode}: {stderr}"
        );
    }
}

/// The launcher describes Bytes in an argument's rows as lane kind 10, which
/// no helper reads as text, at every depth.
#[test]
fn bytes_in_a_collection_argument_have_their_own_lane_kind() {
    use crate::native_ssa::launcher::flat::metadata::descriptor;
    let dir = tempfile::tempdir().unwrap();
    let source =
        "main(xs) : Seq (Int, Bytes, Option (Seq (Map String Bytes))) → Int ← length(xs)\n";
    let bytes = metadata(dir.path(), source);
    let params = Metadata::decode(&bytes).unwrap().params;
    let mut layout = &params[0];
    while let Value::Typed(_, inner) = layout {
        layout = inner;
    }
    let Value::Collection(Container::Sequence, item) = layout else {
        panic!("{layout:?}");
    };
    let mut entries = Vec::new();
    descriptor::describe(Container::Sequence, item, &mut entries);
    let (text, offsets) = descriptor::encode(&mut entries).unwrap();
    // The count of lanes and of words, two bytes each. Then for each lane its
    // kind, and five bytes for its place and rows.
    let kinds: Vec<Vec<u8>> = offsets
        .iter()
        .map(|&at| {
            let entry = &text.as_bytes()[at..];
            let lanes = entry[4..].chunks(6).take(entry[0].into());
            lanes.map(|lane| lane[0]).collect()
        })
        .collect();
    assert_eq!(kinds, [vec![1, 10, 1, 7], vec![8], vec![3, 10]]);
}

/// A collection whose rows can hold such a collection again is shared, and so
/// is whatever holds a shared one. Nothing else changes.
#[test]
fn collections_that_contain_themselves_are_shared() {
    use crate::native_ssa::launcher::flat::metadata::descriptor::{
        self, Child::Entry, Lane, Lane::Rows, Row,
    };
    let row = |lanes: &[Lane]| Row {
        lanes: lanes.to_vec(),
        key: 0,
    };
    let kinds = |rows: &[Row]| {
        let mut rows = rows.to_vec();
        descriptor::recursive(&mut rows);
        let (text, offsets) = descriptor::encode(&mut rows).unwrap();
        let entries = offsets.iter().map(|&at| &text.as_bytes()[at..]);
        entries
            .map(|entry| {
                let lanes = entry[4..].chunks(6).take(entry[0].into());
                lanes.map(|lane| lane[0]).collect()
            })
            .collect::<Vec<Vec<u8>>>()
    };
    // Seq (Seq (Seq String)), and a table of them.
    let plain = [
        row(&[Rows(false, Entry(1))]),
        row(&[Rows(false, Entry(2)), Lane::Word]),
        row(&[Lane::Text]),
        row(&[Rows(true, Entry(1))]),
    ];
    assert_eq!(kinds(&plain), [vec![7], vec![7, 1], vec![3], vec![8]]);
    // J ← Text(String) | Arr(Seq J) | Obj(Map String J), a sequence of J in a
    // row, a sequence of that, and one that J holds but that ends.
    let json = [
        row(&[Rows(false, Entry(2)), Lane::Word]),
        row(&[Rows(false, Entry(0))]),
        row(&[
            Lane::Word,
            Lane::Text,
            Rows(false, Entry(2)),
            Rows(true, Entry(3)),
            Rows(false, Entry(4)),
        ]),
        row(&[
            Lane::Text,
            Lane::Word,
            Lane::Text,
            Rows(false, Entry(2)),
            Rows(true, Entry(3)),
            Rows(false, Entry(4)),
        ]),
        row(&[Lane::Bytes]),
    ];
    let marked = [
        vec![64 | 12, 1],
        vec![64 | 12],
        vec![64 | 1, 3, 12, 13, 7],
        vec![64 | 3, 1, 3, 12, 13, 7],
        vec![10],
    ];
    assert_eq!(kinds(&json), marked);
    // Two types that lead to each other, listed from either end.
    let ring = [row(&[Rows(true, Entry(1))]), row(&[Rows(false, Entry(0))])];
    assert_eq!(kinds(&ring), [vec![64 | 13], vec![64 | 12]]);
    // Without `recursive`, a cycle alone is no reason.
    let (text, _) = descriptor::encode(&mut ring.to_vec()).unwrap();
    assert_eq!(text.as_bytes()[4], 8);
}

/// A box is one lane of a result, and only a launcher that knows boxes decodes
/// it. The rows of an argument that could hold one count their owners.
#[test]
fn boxes_are_strict_metadata() {
    use crate::native_ssa::launcher::flat::metadata::descriptor;
    const BOXED: u8 = 37;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let head = "pub type T ← Leaf | Node(T, Int)\npub type J ← Null | Arr(Seq J)\n";
    let source = |rest| format!("{head}{rest}\n");
    let bytes = metadata(root, &source("main(n) : Int → Option T ← Some(Leaf())"));
    let decoded = Metadata::decode(&bytes).unwrap();
    assert!(decoded.needs_boxes());
    let mut lanes = 0;
    (decoded.result.values()).for_each(|value| value.lanes(&mut |_| lanes += 1));
    assert_eq!(lanes, 2, "the tag of the Option, and the box");
    let boxes: Vec<_> = (0..bytes.len()).filter(|&at| bytes[at] == BOXED).collect();
    let [_, at] = boxes[..] else {
        panic!("{boxes:?}")
    };
    // The field of Node. Only a variant has a box, and it cannot be left out,
    // because the lanes of the value would never end.
    for replaced in [&[BOXED, BOXED][..], &[BOXED, 0], &[]] {
        let mut wrong = bytes.clone();
        wrong.splice(at..=at, replaced.iter().copied());
        assert!(Metadata::decode(&wrong).is_none(), "{replaced:?}");
    }
    // A collection already lies between these values.
    let bytes = metadata(root, &source("main(n) : Int → J ← Arr([Null()])"));
    assert!(!Metadata::decode(&bytes).unwrap().needs_boxes());

    let bytes = metadata(
        root,
        &source("main(xs) : Seq (Int, Seq T) → Int ← length(xs)"),
    );
    let params = Metadata::decode(&bytes).unwrap().params;
    let mut layout = &params[0];
    while let Value::Typed(_, inner) = layout {
        layout = inner;
    }
    let Value::Collection(Container::Sequence, item) = layout else {
        panic!("{layout:?}");
    };
    let mut entries = Vec::new();
    descriptor::describe(Container::Sequence, item, &mut entries);
    let (text, offsets) = descriptor::encode(&mut entries).unwrap();
    let kinds: Vec<Vec<u8>> = (offsets.iter())
        .map(|&at| {
            let entry = &text.as_bytes()[at..];
            let lanes = entry[4..].chunks(6).take(entry[0].into());
            lanes.map(|lane| lane[0]).collect()
        })
        .collect();
    // An Int and a shared sequence; a box; the row of the box.
    assert_eq!(kinds, [vec![64 | 1, 12], vec![64 | 11], vec![64 | 32 | 11]]);
}
