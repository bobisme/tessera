use serde::{
    Deserialize, Deserializer,
    de::{self, MapAccess, Visitor},
};
use serde_json::{Value, json, value::RawValue};
use std::{collections::BTreeSet, fmt, path::Path};
use tessera::{
    modules::{EffectBindings, EffectGrants, Linked, OrderedPlan, Project, VirtualProvider},
    random::{Distribution, Key, Label},
};

#[derive(Debug, PartialEq, Eq)]
enum Document {
    Null,
    Boolean(bool),
    Number(String),
    Text(String),
    List(Vec<Self>),
    Object(Vec<(String, Self)>),
}

// Serde checks one raw value at a time. Re-decode strings and keys because a
// raw value alone does not establish that escape sequences encode scalars.
// Numbers stay raw, and visiting object entries preserves duplicates and order.
fn oracle(input: &[u8]) -> serde_json::Result<Document> {
    decode_raw(serde_json::from_slice(input)?)
}

fn decode_raw(raw: &RawValue) -> serde_json::Result<Document> {
    let source = raw.get();
    Ok(match source.as_bytes()[0] {
        b'n' => Document::Null,
        b't' => Document::Boolean(true),
        b'f' => Document::Boolean(false),
        b'"' => Document::Text(serde_json::from_str(source)?),
        b'[' => Document::List(
            serde_json::from_str::<Vec<&RawValue>>(source)?
                .into_iter()
                .map(decode_raw)
                .collect::<serde_json::Result<_>>()?,
        ),
        b'{' => serde_json::from_str(source)?,
        _ => Document::Number(source.into()),
    })
}

impl<'de> Deserialize<'de> for Document {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct OrderedObject;

        impl<'de> Visitor<'de> for OrderedObject {
            type Value = Document;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("an object with distinct decoded keys")
            }

            fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<Self::Value, M::Error> {
                let mut seen = BTreeSet::new();
                let mut fields = Vec::new();
                while let Some((key, value)) = map.next_entry::<String, &RawValue>()? {
                    if !seen.insert(key.clone()) {
                        return Err(de::Error::custom("duplicate decoded key"));
                    }
                    fields.push((key, decode_raw(value).map_err(de::Error::custom)?));
                }
                Ok(Document::Object(fields))
            }
        }

        deserializer.deserialize_map(OrderedObject)
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Input {
    Text(String),
    Bytes(Vec<u8>),
}

impl Input {
    fn as_bytes(&self) -> &[u8] {
        match self {
            Self::Text(text) => text.as_bytes(),
            Self::Bytes(bytes) => bytes,
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Rejection {
    name: String,
    input: Input,
    offset: usize,
    path: Vec<PathPart>,
    code: String,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum PathPart {
    Field(String),
    Element(usize),
}

fn rejections() -> Vec<Rejection> {
    serde_json::from_str(include_str!("fixtures/roundtrip/json-corpus.json")).unwrap()
}

const NESTED: &str =
    r#" {"z":[9007199254740993,true,null,{},[]],"a":{"λ":"\u0000\ud83d\ude42","exp":-0.00E+004}} "#;

fn link() -> Linked {
    let source =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/roundtrip/json-conformance.tes");
    Project::load(source).unwrap().link().unwrap()
}

fn limits(bytes: i64, depth: i64, nodes: i64, token_bytes: i64) -> Value {
    json!({"bytes": bytes, "depth": depth, "nodes": nodes, "tokenBytes": token_bytes})
}

fn permissive_limits() -> Value {
    limits(1_048_576, 64, 100_000, 65_536)
}

const ENCODE_OK: &str = "⟨stage: \"encode\", result: Ok(";
const DECODE_ERROR: &str = "⟨stage: \"decode\", result: Err(";

fn run(plan: &OrderedPlan<'_>, input: &[u8], text: bool, limits: &Value) -> String {
    let arguments = if text {
        json!([[], {"some": std::str::from_utf8(input).unwrap()}, null, limits])
    } else {
        json!([input, null, null, limits])
    };
    run_arguments(plan, &arguments)
}

fn run_chunks(plan: &OrderedPlan<'_>, chunks: &[&[u8]], limits: &Value) -> String {
    run_arguments(plan, &json!([[], null, {"some": chunks}, limits]))
}

fn run_arguments(plan: &OrderedPlan<'_>, arguments: &Value) -> String {
    let grants = EffectGrants::default();
    let mut provider = VirtualProvider::default();
    let mut bindings = EffectBindings::new(&mut provider, &grants, &grants, &grants);
    plan.run(&arguments.to_string(), false, &mut bindings)
        .unwrap_or_else(|error| panic!("arguments {arguments}: {error}"))
        .0
}

fn encoded(output: &str) -> Option<Vec<u8>> {
    let bytes = output.strip_prefix(ENCODE_OK)?.strip_suffix(")⟩")?;
    Some(serde_json::from_str(bytes).expect("Tessera result is a byte array"))
}

fn rejection(offset: usize, path: &[PathPart], code: &str) -> String {
    let path = path
        .iter()
        .map(|part| match part {
            PathPart::Field(name) => format!("Field({name:?})"),
            PathPart::Element(index) => format!("Element({index})"),
        })
        .collect::<Vec<_>>()
        .join(", ");
    format!("{DECODE_ERROR}⟨byteOffset: {offset} ∥ path: [{path}] ∥ code: {code:?}⟩)⟩")
}

// Generate grammar-shaped documents first so the byte mutations explore
// states beyond the first token. Keep arbitrary bytes as a separate mode.
fn nested_document(depth: usize, leaf: &str) -> String {
    let mut json = leaf.to_owned();
    for level in 0..depth {
        json = if level % 2 == 0 {
            format!("[{json},false]")
        } else {
            format!("{{\"z\":{json},\"x\":null}}")
        };
    }
    json
}

fn fuzz_inputs(seed: u64) -> impl Iterator<Item = (bool, Vec<u8>)> {
    let byte = Key::new(seed)
        .derive(Label::Text("json-conformance/1".into()))
        .prepare(Distribution::UniformI64 {
            lower: 0,
            upper: 256,
        })
        .unwrap();
    (0..512_u64).map(move |draw| {
        let sampled = |index| byte.at(draw * 64 + index).unwrap() as u8;
        let depth = usize::from(sampled(0) % 9);
        let leaves = [
            "null",
            "true",
            "9007199254740993",
            "-0.001E-023",
            "1e999",
            r#""\u0000\ud83d\ude42λ""#,
            "[]",
            "{}",
        ];
        let leaf = leaves[usize::from(sampled(1)) % leaves.len()];
        let mut input = nested_document(depth, leaf).into_bytes();
        let at = usize::from(sampled(2)) % input.len();
        let mutation = sampled(3);
        match draw % 6 {
            0 => return (true, input),
            1 => {
                input.remove(at);
            }
            2 => input[at] = mutation,
            3 => input.insert(at, mutation),
            4 => input.truncate(at),
            _ => input = (4..4 + u64::from(sampled(4) % 33)).map(sampled).collect(),
        }
        (false, input)
    })
}

#[test]
fn independent_oracle_preserves_order_tokens_and_scalars() {
    use Document::*;

    assert_eq!(
        oracle(NESTED.as_bytes()).unwrap(),
        Object(vec![
            (
                "z".into(),
                List(vec![
                    Number("9007199254740993".into()),
                    Boolean(true),
                    Null,
                    Object(vec![]),
                    List(vec![]),
                ]),
            ),
            (
                "a".into(),
                Object(vec![
                    ("λ".into(), Text("\0🙂".into())),
                    ("exp".into(), Number("-0.00E+004".into())),
                ]),
            ),
        ])
    );
    assert_eq!(oracle(b"1e999").unwrap(), Number("1e999".into()));
}

#[test]
fn minimized_rejections_match_first_error_and_byte_path() {
    let linked = link();
    let plan = linked.scalar_plan().unwrap();
    let limits = permissive_limits();
    for case in rejections() {
        let input = case.input.as_bytes();
        assert!(oracle(input).is_err(), "{}", case.name);
        let expected = rejection(case.offset, &case.path, &case.code);
        assert_eq!(run(&plan, input, false, &limits), expected, "{}", case.name);
        if std::str::from_utf8(input).is_ok() {
            assert_eq!(run(&plan, input, true, &limits), expected, "{}", case.name);
        }
        assert_splits(&plan, input, &limits, &expected);
    }
}

#[test]
fn independent_decoder_matches_the_full_generated_corpus() {
    let linked = link();
    let plan = linked.scalar_plan().unwrap();
    let limits = permissive_limits();
    let mut valid = 0;
    let mut invalid = 0;
    for (index, (unmodified, input)) in fuzz_inputs(71).enumerate() {
        let output = run(&plan, &input, false, &limits);
        let drip = input.chunks(1).collect::<Vec<_>>();
        assert_eq!(
            run_chunks(&plan, &drip, &limits),
            output,
            "seed 71 case {index}: {input:?}"
        );
        if std::str::from_utf8(&input).is_ok() {
            let text = run(&plan, &input, true, &limits);
            assert_eq!(text, output, "seed 71 case {index}: {input:?}");
        }
        match oracle(&input) {
            Ok(expected) => {
                valid += 1;
                let bytes = encoded(&output)
                    .unwrap_or_else(|| panic!("seed 71 case {index}, input {input:?}: {output}"));
                assert_eq!(
                    oracle(&bytes).unwrap(),
                    expected,
                    "seed 71 case {index}: {input:?}",
                );
            }
            Err(error) => {
                assert!(!unmodified, "{error}");
                assert!(
                    output.starts_with(DECODE_ERROR),
                    "seed 71 case {index}, input {input:?}: oracle {error}; Tessera {output}",
                );
                invalid += 1;
            }
        }
    }
    assert_eq!(valid + invalid, 512);
    assert!(valid > 0 && invalid > 0);
}

#[test]
fn nested_roundtrip_preserves_order_and_exact_decimal_spelling() {
    let linked = link();
    let plan = linked.scalar_plan().unwrap();
    let limits = permissive_limits();
    let output = run(&plan, NESTED.as_bytes(), false, &limits);
    let bytes = encoded(&output).unwrap();
    let compact =
        r#"{"z":[9007199254740993,true,null,{},[]],"a":{"λ":"\u0000🙂","exp":-0.00E+004}}"#;
    assert_eq!(bytes, compact.as_bytes());
    assert_eq!(oracle(&bytes).unwrap(), oracle(NESTED.as_bytes()).unwrap());
    assert_eq!(run(&plan, &bytes, false, &limits), output);
    assert_splits(&plan, NESTED.as_bytes(), &limits, &output);
    for input in [
        b"".as_slice(),
        b"1",
        b"1e-10 ",
        b"false",
        br#""\uD834\uDD1E""#,
    ] {
        assert_splits(&plan, input, &limits, &run(&plan, input, false, &limits));
    }
}

fn assert_splits(plan: &OrderedPlan<'_>, input: &[u8], limits: &Value, expected: &str) {
    for split in 0..=input.len() {
        let (left, right) = input.split_at(split);
        assert_eq!(
            run_chunks(plan, &[left, b"", right], limits),
            expected,
            "input {input:?} split at byte {split}, limits {limits}",
        );
    }
    assert_eq!(
        run_chunks(plan, &input.chunks(1).collect::<Vec<_>>(), limits),
        expected,
        "one byte per chunk: {input:?}, limits {limits}",
    );
}

#[test]
fn depth_and_byte_budgets_follow_the_next_demanded_value() {
    use PathPart::{Element, Field};

    let linked = link();
    let plan = linked.scalar_plan().unwrap();
    let input = r#"{"λ":[[0]]}"#.as_bytes();
    let expected = oracle(input).unwrap();
    let full = i64::try_from(input.len()).unwrap();
    for (depth, offset, path) in [
        (0, 6, vec![Field("λ".into())]),
        (1, 7, vec![Field("λ".into()), Element(0)]),
        (2, 8, vec![Field("λ".into()), Element(0), Element(0)]),
    ] {
        let budget = limits(full, depth, 4, 8);
        assert_eq!(
            run(&plan, input, false, &budget),
            rejection(offset, &path, "depthLimit"),
        );
    }
    for (cap, path) in [
        (0, vec![]),
        (3, vec![]), // Half of λ inside the object key.
        (6, vec![Field("λ".into())]),
        (9, vec![Field("λ".into()), Element(0), Element(0)]),
        (11, vec![]),
    ] {
        let budget = limits(cap, 3, 4, 8);
        let expected = rejection(cap as usize, &path, "byteLimit");
        assert_eq!(run(&plan, input, false, &budget), expected);
        assert_eq!(run(&plan, input, true, &budget), expected);
        assert_splits(&plan, input, &budget, &expected);
    }
    let budget = limits(full, 3, 4, 8);
    let bytes = encoded(&run(&plan, input, false, &budget)).unwrap();
    assert_eq!(oracle(&bytes).unwrap(), expected);
    assert_eq!(
        run(&plan, input, true, &budget),
        run(&plan, input, false, &budget)
    );
    assert_eq!(
        run(&plan, b"[,] \xff", false, &limits(2, 0, 1, 0)),
        rejection(1, &[Element(0)], "syntax"),
    );
}
