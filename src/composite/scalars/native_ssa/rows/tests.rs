//! Collections with String and Rune fields through the private word ABI, the
//! runtime helpers against the production tables, and the ownership checks
//! that keep borrowed elements inside their collection.
use super::super::{
    sequence::tests::{failure_words, lanes},
    text::tests::run_fixture,
};
use crate::{
    FailureClass,
    composite::scalars::{
        Kind,
        tables::{map_input, set_input, sorted_json},
    },
    modules::{Linked, Project},
    native_ssa::{
        self, FunctionId, Module, Op, SiteId, Terminator, Type,
        storage::{StorageProblem, StorageVerified},
    },
};
use serde_json::{Value, json};
use std::{collections::BTreeSet, fmt::Write, fs, path::Path};

#[allow(dead_code)]
#[path = "../../../../../runtime/native_cpu/rows_v1.rs"]
mod rows_v1;
#[allow(dead_code)]
#[path = "../../../../../runtime/native_cpu/sequence_i64_v1.rs"]
mod sequence_i64_v1;
#[allow(dead_code)]
#[path = "../../../../../runtime/native_cpu/utf8_v1.rs"]
mod utf8_v1;
use rows_v1::{Block, Cell, RUNE, STRING};
mod shared;

const WORDS: [&str; 9] = [
    "",
    "a",
    "b",
    "é",
    "e\u{301}",
    "😀",
    "\u{ffff}",
    "a\u{0}",
    "\"\\\n\u{1}",
];

#[test]
fn replacing_joins_the_pieces_between_matches() {
    let mut texts: Vec<_> = WORDS.map(String::from).into();
    for (a, b) in WORDS.iter().flat_map(|a| WORDS.map(|b| (a, b))) {
        texts.push(format!("{a}{b}{a}{a}{b}"));
    }
    texts.extend(["aaaaa", "x,,y,,,z", "\"\"\"\"\""].map(String::from));
    for text in &texts {
        for needle in WORDS
            .into_iter()
            .chain(["aa", ",,", "\"\"", "longer than eight"])
        {
            for with in ["", "a", "\"", "😀😀"] {
                let found =
                    rows_v1::replace(text, needle, with, |size| Some(Vec::with_capacity(size)));
                let found = String::from_utf8(found.unwrap()).unwrap();
                assert_eq!(
                    found,
                    text.replace(needle, with),
                    "{text:?} {needle:?} {with:?}"
                );
            }
        }
    }
    assert!(rows_v1::replace("a", "a", "b", |_| None).is_none());
}

/// Small deterministic draws; every case is replayable from its number.
fn draw(state: &mut u64, below: usize) -> usize {
    *state = state
        .wrapping_mul(6364136223846793005)
        .wrapping_add(1442695040888963407);
    (*state >> 33) as usize % below
}

fn json_cell(cell: Cell<'_>, kind: u64) -> Value {
    match cell {
        Cell::Text(text) => json!(text),
        Cell::Bytes(bytes) => json!(bytes),
        Cell::Word(word) if kind == RUNE => {
            json!(char::from_u32(word as u32).unwrap().to_string())
        }
        Cell::Word(word) => json!(word),
    }
}

#[test]
fn runtime_tables_match_production_order_duplicates_and_json() {
    let mut state = 1;
    for case in 0..400 {
        let len = draw(&mut state, 12);
        let picks: Vec<_> = (0..len)
            .map(|_| {
                (
                    draw(&mut state, WORDS.len()),
                    draw(&mut state, 5) as i64 - 2,
                )
            })
            .collect();
        for key in [STRING, RUNE] {
            let text = |at: usize| {
                if key == RUNE {
                    &WORDS[1 + at % 4][..WORDS[1 + at % 4].chars().next().unwrap().len_utf8()]
                } else {
                    WORDS[at]
                }
            };
            let cell = |at: usize| match key {
                RUNE => Cell::Word(u32::from(text(at).chars().next().unwrap()).into()),
                _ => Cell::Text(text(at)),
            };
            let kind = if key == RUNE {
                Kind::Rune
            } else {
                Kind::String
            };
            for map in [true, false] {
                let schema = if map { key | 1 << 2 } else { key };
                let input: Value = picks
                    .iter()
                    .map(|&(at, value)| {
                        if map {
                            json!([text(at), value])
                        } else {
                            json!(text(at))
                        }
                    })
                    .collect();
                let expected = if map {
                    map_input(&kind, &Kind::INT, &input)
                } else {
                    set_input(&kind, &input)
                }
                .unwrap();
                let rows = picks
                    .iter()
                    .map(|&(at, value)| [cell(at), Cell::Word(if map { value } else { 0 })]);
                let table = Block::table(schema, picks.len(), rows).unwrap();
                let first_seen: Vec<_> = (0..table.handle()[1] as usize)
                    .map(|row| {
                        let key = json_cell(table.cell(row, 0).unwrap(), key);
                        match table.cell(row, 1) {
                            Some(value) => json!([key, json_cell(value, 1)]),
                            None => key,
                        }
                    })
                    .collect();
                assert_eq!(
                    Value::from(first_seen),
                    production_order(&input, map),
                    "case {case}"
                );
                let mut out = [0; 3];
                unsafe {
                    rows_v1::nc_rows_sorted_v1(
                        table.handle().as_ptr(),
                        out.as_mut_ptr(),
                        std::ptr::null_mut(),
                    )
                };
                assert_eq!(out[2], 0);
                let sorted =
                    unsafe { std::slice::from_raw_parts(out[0] as *const u8, out[1] as usize) };
                assert_eq!(
                    std::str::from_utf8(sorted).unwrap(),
                    sorted_json(&expected).to_string(),
                    "case {case}"
                );
                let null = std::ptr::null_mut();
                unsafe { utf8_v1::nc_utf8_release_v1(out.as_ptr(), null, null) };
            }
        }
    }
}

/// First position and last value of each key, by exact JSON string equality.
fn production_order(input: &Value, map: bool) -> Value {
    let mut entries: Vec<Value> = Vec::new();
    for item in input.as_array().unwrap() {
        let key = |item: &Value| if map { item[0].clone() } else { item.clone() };
        match entries.iter_mut().find(|entry| key(entry) == key(item)) {
            Some(entry) => *entry = item.clone(),
            None => entries.push(item.clone()),
        }
    }
    Value::from(entries)
}

#[test]
fn runtime_words_split_at_the_production_whitespace() {
    let production = icu_properties::CodePointSetData::new::<icu_properties::props::WhiteSpace>();
    for rune in '\0'..=char::MAX {
        assert_eq!(
            utf8_v1::whitespace(rune),
            production.contains(rune),
            "{rune:?}"
        );
    }
}

/// A leaf of the published words, named by its source type. A leading `?`
/// adds the presence tag of an Option.
type Leaf = (&'static str, &'static str);

fn widths(ty: &str) -> usize {
    usize::from(ty.starts_with('?'))
        + match ty.trim_start_matches('?') {
            "Int" | "I64" | "Bool" | "Rune" => 1,
            _ => 2,
        }
}

/// Int sequences are word spans, not rows.
fn span(ty: &str) -> bool {
    matches!(ty, "Seq Int" | "Seq (Int, Int)")
}

fn field(name: &str) -> u64 {
    match name {
        "Int" | "I64" => 1,
        "Rune" => 2,
        "String" => 3,
        _ => panic!("{name}"),
    }
}

fn schema(ty: &str) -> u64 {
    let names: Vec<_> = ty
        .split([' ', '(', ')', ','])
        .filter(|name| !name.is_empty())
        .skip(1)
        .collect();
    field(names[0]) | names.get(1).map_or(0, |name| field(name) << 2)
}

fn cell(ty: u64, value: &Value) -> String {
    match ty {
        1 => format!("Cell::Word({value})"),
        2 => format!(
            "Cell::Word({:?} as i64)",
            value.as_str().unwrap().chars().next().unwrap()
        ),
        _ => format!("Cell::Text({:?})", value.as_str().unwrap()),
    }
}

/// Push the words of each argument, keeping its storage in `input{n}`.
fn arguments(fixture: &mut String, params: &[&str], inputs: &Value) {
    fixture.push_str("let mut args = Vec::<u64>::new();\n");
    for (n, (&ty, input)) in params.iter().zip(inputs.as_array().unwrap()).enumerate() {
        match ty {
            "Int" | "I64" => writeln!(fixture, "let input{n} = (); args.push({input}i64 as u64);"),
            "String" => writeln!(
                fixture,
                "let input{n} = String::from({:?}); args.extend(if input{n}.is_empty() {{ [0, 0] }} else {{ [input{n}.as_ptr() as u64, input{n}.len() as u64] }});",
                input.as_str().unwrap()
            ),
            _ if span(ty) => {
                let words: Vec<_> = input
                    .as_array()
                    .unwrap()
                    .iter()
                    .flat_map(|item| item.as_array().cloned().unwrap_or(vec![item.clone()]))
                    .collect();
                writeln!(
                    fixture,
                    "let input{n}: Vec<i64> = vec!{}; args.extend([input{n}.as_ptr() as u64, input{n}.len() as u64]);",
                    Value::from(words)
                )
            }
            _ => {
                let schema = schema(ty);
                let rows: Vec<_> = input
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|item| {
                        if schema >> 2 == 0 {
                            format!("[{}, Cell::Word(0)]", cell(schema, item))
                        } else {
                            format!("[{}, {}]", cell(schema & 3, &item[0]), cell(schema >> 2, &item[1]))
                        }
                    })
                    .collect();
                let build = if ty.starts_with("Seq") { "collect" } else { "table" };
                writeln!(
                    fixture,
                    "let rows{n}: Vec<[Cell<'_>; 2]> = vec![{}]; let input{n} = Block::{build}({schema}, rows{n}.len(), rows{n}.into_iter()).unwrap(); args.extend(input{n}.handle());",
                    rows.join(",")
                )
            }
        }
        .unwrap();
    }
}

const HARNESS: &str = r#"
/// The packaged helper needs ICU data; these inputs lower the same way here.
#[unsafe(no_mangle)]
unsafe extern "C" fn nc_unicode_lower_v1(args: *const u64, out: *mut u64, failure: *mut u64) -> u32 {
    let [address, bytes] = unsafe { args.cast::<[u64; 2]>().read() };
    let lower = unsafe { utf8_v1::text(address, bytes) }.unwrap().to_lowercase();
    unsafe { utf8_v1::nc_utf8_copy_v1([lower.as_ptr() as u64, lower.len() as u64].as_ptr(), out, failure) }
}
use rows_v1::{Block, Cell};
use sequence_i64_v1::accounting as blocks;
use utf8_v1::accounting as texts;
fn invoke(args: &[u64], out: &mut [u64], failure: &mut [u64; 4]) -> u32 {
    unsafe { tessera_fn(args.as_ptr(), out.as_mut_ptr(), failure.as_mut_ptr()) }
}
/// Acquisitions, releases and live bytes of both allocation classes.
fn counts() -> [usize; 6] {
    let (a, b) = (blocks::counts(), texts::counts());
    [a.0, a.1, a.2, b.0, b.1, texts::bytes().0]
}
fn balanced(before: [usize; 6]) {
    let after = counts();
    assert_eq!(after[0] - before[0], after[1] - before[1]);
    assert_eq!(after[3] - before[3], after[4] - before[4]);
    assert_eq!([after[2], after[5]], [before[2], before[5]]);
}
fn word(kind: u64, word: u64) -> String {
    match kind { 2 => format!("{:?}", char::from_u32(word as u32).unwrap()), _ => (word as i64).to_string() }
}
/// Render the published words, then release every owner exactly once.
fn take(out: &[u64], layout: &[(&str, &str, u64)]) -> String {
    let (mut text, mut at, mut owners) = (String::new(), 0, std::collections::HashSet::new());
    for &(prefix, ty, schema) in layout {
        text.push_str(prefix);
        let optional = ty.starts_with('?');
        let present = !optional || out[at] == 1;
        if optional { assert!(out[at] < 2); at += 1; }
        let ty = ty.trim_start_matches('?');
        let leaf = match ty {
            "Int" => { at += 1; word(1, out[at - 1]) }
            "Rune" => { at += 1; if present { word(2, out[at - 1]) } else { assert_eq!(out[at - 1], 0); String::new() } }
            "Bool" => { at += 1; (out[at - 1] == 1).to_string() }
            _ => {
                let owner = [out[at], out[at + 1]];
                at += 2;
                assert!(owner[1] == 0 || owners.insert(owner[0]), "shared owner");
                assert!(present || owner == [0, 0]);
                if ty == "String" {
                    let bytes = if owner[1] == 0 { &[][..] } else { unsafe { std::slice::from_raw_parts(owner[0] as *const u8, owner[1] as usize) } };
                    let text = format!("{:?}", std::str::from_utf8(bytes).unwrap());
                    unsafe { utf8_v1::nc_utf8_release_v1(owner.as_ptr(), std::ptr::null_mut(), std::ptr::null_mut()) };
                    text
                } else if ty == "Seq Int" || ty == "Seq (Int, Int)" {
                    let items = if owner[1] == 0 { &[][..] } else { unsafe { std::slice::from_raw_parts(owner[0] as *const i64, owner[1] as usize) } };
                    let text = if ty == "Seq Int" { format!("{items:?}") } else {
                        let pairs: Vec<_> = items.chunks_exact(2).map(|pair| (pair[0], pair[1])).collect();
                        format!("{pairs:?}")
                    };
                    unsafe { sequence_i64_v1::nc_seq_i64_release_v1(owner.as_ptr(), std::ptr::null_mut(), std::ptr::null_mut()) };
                    text
                } else {
                    let block = unsafe { Block::admit(schema, !ty.starts_with("Seq"), owner) }.expect("published rows");
                    let cell = |row, at, kind| match block.cell(row, at).unwrap() { Cell::Text(text) => format!("{text:?}"), Cell::Word(w) => word(kind, w as u64), Cell::Bytes(_) => unreachable!() };
                    let rows: Vec<_> = (0..owner[1] as usize).map(|row| {
                        let key = cell(row, 0, schema & 3);
                        if schema >> 2 == 0 { key } else { format!("({key}, {})", cell(row, 1, schema >> 2)) }
                    }).collect();
                    let open = if ty.starts_with("Map") { "Map " } else if ty.starts_with("Set") { "Set " } else { "" };
                    format!("{open}[{}]", rows.join(", "))
                }
            }
        };
        text += &if !optional { leaf } else if present { format!("Some({leaf})") } else { "None".into() };
    }
    assert_eq!(at + 1, out.len());
    assert_eq!(out[at], 71);
    text
}
fn main() {
"#;

pub(in crate::composite::scalars::native_ssa) fn link(root: &Path, source: &str) -> Linked {
    let entry = root.join("entry.tes");
    fs::write(&entry, source).unwrap();
    Project::load(&entry).unwrap().link().unwrap()
}

/// Compare each case with the interpreter on both emitters, then refuse each
/// allocation of the last successful case in turn.
pub(in crate::composite::scalars::native_ssa) fn compare(
    source: &str,
    params: &[&str],
    layout: &[Leaf],
    end: &str,
    cases: &[Value],
) {
    compare_in(false, source, params, layout, end, cases);
}

/// [`compare`], in the general value profile if `values`.
pub(in crate::composite::scalars::native_ssa) fn compare_in(
    values: bool,
    source: &str,
    params: &[&str],
    layout: &[Leaf],
    end: &str,
    cases: &[Value],
) {
    let dir = tempfile::tempdir().unwrap();
    let linked = link(dir.path(), source);
    compare_linked(values, dir.path(), &linked, params, layout, end, cases);
}

pub(in crate::composite::scalars::native_ssa) fn compare_linked(
    values: bool,
    root: &Path,
    linked: &Linked,
    params: &[&str],
    layout: &[Leaf],
    end: &str,
    cases: &[Value],
) {
    let reference = linked.scalar_plan().unwrap();
    let consume = |checked: StorageVerified<'_>, entry: FunctionId| {
        let module = checked.ssa();
        let mut admitted = native_ssa::sequence::admitted(module);
        admitted.extend(native_ssa::text::admitted(module));
        admitted.extend(native_ssa::rows::admitted(module));
        let runtime = Path::new(env!("CARGO_MANIFEST_DIR")).join("runtime/native_cpu");
        let mut fixture = String::from("#![allow(dead_code, unused, dropping_copy_types)]\n");
        for name in ["sequence_i64_v1", "utf8_v1", "bytes_v1", "rows_v1"] {
            let path = runtime.join(format!("{name}.rs"));
            writeln!(fixture, "#[path={path:?}] mod {name};").unwrap();
        }
        writeln!(fixture, "unsafe extern \"C\" {{ #[link_name = \"tessera_fn_{}\"] fn tessera_fn(a: *const u64, r: *mut u64, f: *mut u64) -> u32; }}", entry.0).unwrap();
        fixture.push_str(HARNESS);
        let words = layout.iter().map(|leaf| widths(leaf.1)).sum::<usize>() + 1;
        let described: Vec<_> = layout
            .iter()
            .map(|&(prefix, ty)| {
                let inner = ty.trim_start_matches('?');
                let rows = !span(inner) && inner.contains(' ');
                (prefix, ty, if rows { schema(inner) } else { 0 })
            })
            .collect();
        writeln!(fixture, "let layout = &{described:?};").unwrap();
        for input in cases {
            fixture.push_str("{ let start = counts();\n");
            arguments(&mut fixture, params, input);
            writeln!(fixture, "let before = counts(); let mut out = [71u64; {words}]; let mut failure = [91,92,93,94];").unwrap();
            let result =
                reference
                    .scalar_plan()
                    .run_ordered(&input.to_string(), false, None, true, false);
            match result {
                Ok((output, warnings)) => {
                    assert!(warnings.is_empty(), "{warnings:?}");
                    let expected = output
                        .trim_end()
                        .strip_suffix(end)
                        .unwrap_or_else(|| panic!("{output}"));
                    fixture.push_str("assert_eq!(invoke(&args, &mut out, &mut failure), 0); assert_eq!(failure, [91,92,93,94]);\n");
                    // Published owners outlive the inputs.
                    for n in 0..params.len() {
                        writeln!(fixture, "drop(input{n});").unwrap();
                    }
                    writeln!(
                        fixture,
                        "assert_eq!(take(&out, layout), {expected:?}); balanced(start);"
                    )
                    .unwrap();
                }
                Err(failure) => {
                    let expected = linked.execution_failure(failure);
                    let lanes = lanes(&expected);
                    // An inlined helper has one equal site for each call.
                    let sites: Vec<_> = (0..module.failure_sites.len())
                        .filter(|&site| {
                            linked
                                .native_sequence_failure(module, SiteId(site), &lanes)
                                .as_ref()
                                == Some(&expected)
                        })
                        .map(|site| failure_words(site, &lanes))
                        .collect();
                    assert!(!sites.is_empty(), "{expected:?}\n{}", module.dump(None));
                    writeln!(fixture, "assert_eq!(invoke(&args, &mut out, &mut failure), 1); assert_eq!(out, [71; {words}]); assert!([{}].contains(&failure), \"{{failure:?}}\"); balanced(before);", sites.join(", ")).unwrap();
                }
            }
            fixture.push_str("}\n");
        }
        let aborts: Vec<_> = module
            .failure_sites
            .iter()
            .enumerate()
            .filter(|(_, site)| {
                // A join reports a refused allocation as the interpreter does.
                let joins = site.message.as_deref() == Some("cannot allocate joined rows");
                site.class == FailureClass::HostAbort || joins
            })
            .map(|(index, _)| index)
            .collect();
        let succeeds = |case: &&Value| {
            let plan = reference.scalar_plan();
            plan.run_ordered(&case.to_string(), false, None, true, false)
                .is_ok()
        };
        let last = cases.iter().rfind(succeeds).expect("a case that succeeds");
        arguments(&mut fixture, params, last);
        writeln!(
                fixture,
                r#"
    let aborts: &[u64] = &{aborts:?};
    let start = counts();
    let mut out = [71u64; {words}]; let mut failure = [91,92,93,94];
    assert_eq!(invoke(&args, &mut out, &mut failure), 0);
    let made = counts();
    take(&out, layout);
    let attempts = [made[0] - start[0], made[3] - start[3]];
    for class in 0..2 {{
        for allowed in 0.. {{
            let before = counts();
            if class == 0 {{ blocks::deny_after(allowed) }} else {{ texts::deny_after(allowed) }}
            let mut out = [71u64; {words}]; let mut failure = [91,92,93,94];
            let failed = invoke(&args, &mut out, &mut failure);
            if class == 0 {{ blocks::deny_after(usize::MAX) }} else {{ texts::deny_after(usize::MAX) }}
            // Lists for deep values are refused too, but not counted.
            if failed == 0 && allowed >= attempts[class] {{
                take(&out, layout);
                balanced(before);
                break;
            }}
            assert_eq!(failed, 1, "denied allocation {{class}}/{{allowed}}");
            assert_eq!(out, [71; {words}]);
            assert!(aborts.contains(&failure[0]), "{{failure:?}}");
            assert_eq!(failure[1..], [0,0,94]);
            balanced(before);
        }}
    }}
}}"#
            )
            .unwrap();
        run_fixture(root, module, &admitted, fixture);
    };
    if values {
        linked.with_native_values(consume)
    } else {
        linked.with_native_tables(consume)
    }
    .unwrap_or_else(|failure| panic!("{}\n{failure:?}", linked.source));
}

const HEAD: &str = "use std.collections as c\nuse std.seq as seq\nuse std.text (lower, words)\n";

fn text_cases() -> Vec<Value> {
    vec![
        json!(["", [], 0]),
        json!(["B a\u{2003}É\tB", [""], 0]),
        json!(["a", ["b"], 1]),
        json!(["É x", ["a", "É x", "", "a"], -1]),
        json!(["Zz É b a b", ["é", "b 😀", "é", "a", "b"], 1]),
    ]
}

#[test]
fn sequences_copy_borrow_and_publish_independent_owners() {
    let run = |ty: &str, body: &str, layout: &[Leaf], end: &str| {
        let source =
            format!("{HEAD}main(s, xs, k) : String × Seq String × Int → {ty} ←\n  {body}\n");
        compare(
            &source,
            &["String", "Seq String", "Int"],
            layout,
            end,
            &text_cases(),
        );
    };
    run(
        "⟨a: Seq String ∥ b: Seq String ∥ c: String ∥ d: Seq Rune ∥ e: Seq (String, Int) ∥ f: Seq Int⟩",
        "t ← words(s)\n  ⟨a: t ∥ b: t ∥ c: s ∥ d: toRunes(s) ∥ e: [(s, k), (\"\", 2)] ∥ f: map(w ↦ length w, xs)⟩",
        &[
            ("⟨a: ", "Seq String"),
            (", b: ", "Seq String"),
            (", c: ", "String"),
            (", d: ", "Seq Rune"),
            (", e: ", "Seq (String, Int)"),
            (", f: ", "Seq Int"),
        ],
        "⟩",
    );
    // Callbacks that borrow, allocate and choose between the two.
    run(
        "(Seq String, Seq String)",
        "(map(w ↦ if w = \"a\" then s else lower(w), xs), map(w ↦ if length(words(w)) > 1 then words(w)[1] else w, xs))",
        &[("⟨result: (", "Seq String"), (", ", "Seq String")],
        ")⟩",
    );
    // Fold state is borrowed, moved from the iteration, or unchanged.
    run(
        "⟨a: String ∥ b: String ∥ c: String⟩",
        "⟨a: fold((a, b) ↦ if a < b then b else a, \"\", xs) ∥ b: fold((a, b) ↦ lower(b), s, xs) ∥ c: fold((a, b) ↦ if b = s then xs[k] else a, s, xs)⟩",
        &[("⟨a: ", "String"), (", b: ", "String"), (", c: ", "String")],
        "⟩",
    );
    run(
        "⟨o: Option (Seq String) ∥ g: Option String ∥ p: (Seq String, Seq String) ∥ z: Seq String⟩",
        "p ← seq.partition(w ↦ w < \"b\", words(s))\n  ⟨o: seq.set(k, s, xs) ∥ g: seq.get(k, xs) ∥ p: p ∥ z: slice(k, length xs, xs)⟩",
        &[
            ("⟨o: ", "?Seq String"),
            (", g: ", "?String"),
            (", p: (", "Seq String"),
            (", ", "Seq String"),
            ("), z: ", "Seq String"),
        ],
        "⟩",
    );
}

#[test]
fn tables_keep_first_positions_and_last_values() {
    let run = |ty: &str, body: &str, layout: &[Leaf], end: &str| {
        let source =
            format!("{HEAD}main(s, m, k) : String × Map String Int × Int → {ty} ←\n  {body}\n");
        let cases = [
            json!(["", [], 0]),
            json!(["a b", [["a b", 1]], 0]),
            json!(["é a", [["a", 1], ["é a", 5], ["a", 3]], 2]),
            json!(["b", [["", 1], ["b", 5], ["é", i64::MIN]], 2]),
        ];
        compare(
            &source,
            &["String", "Map String Int", "Int"],
            layout,
            end,
            &cases,
        );
    };
    run(
        "⟨f: Map String Int ∥ i: Map String Int ∥ r: Map String Int ∥ e: Seq (String, Int) ∥ l: Option Int ∥ j: String ∥ q: Bool⟩",
        "i ← c.mapInsert(s, k, m)\n  r ← c.mapRemove(s, i)\n  ⟨f: c.frequencies(words(lower(s))) ∥ i: i ∥ r: r ∥ e: c.mapEntries(c.mapInsert(s, 1, r)) ∥ l: c.mapLookup(s, m) ∥ j: c.serializeSorted(i) ∥ q: i = m⟩",
        &[
            ("⟨f: ", "Map String Int"),
            (", i: ", "Map String Int"),
            (", r: ", "Map String Int"),
            (", e: ", "Seq (String, Int)"),
            (", l: ", "?Int"),
            (", j: ", "String"),
            (", q: ", "Bool"),
        ],
        "⟩",
    );
    run(
        "⟨v: Map Int String ∥ w: Map String String ∥ g: String ∥ t: Set String ∥ n: Int ∥ u: Map Rune Int⟩",
        "v ← c.mapFromEntries(map(e ↦ flip(e), c.mapEntries(m)))\n  ⟨v: c.mapInsert(k, s, v) ∥ w: c.mapInsert(s, \"\", c.mapFromEntries([(\"x\", s)])) ∥ g: c.mapGet(5, v) ∥ t: c.setInsert(s, c.setFromItems(words(s))) ∥ n: c.mapGet(s, m) ∥ u: c.frequencies(s)⟩\n\nflip(e) ←\n  match e\n    (a, b) → (b, a)",
        &[
            ("⟨v: ", "Map Int String"),
            (", w: ", "Map String String"),
            (", g: ", "String"),
            (", t: ", "Set String"),
            (", n: ", "Int"),
            (", u: ", "Map Rune Int"),
        ],
        "⟩",
    );
}

/// Values leave their map for an update and come back. Refusing each allocation
/// in turn covers those between the two, where the map has a hole. A value of
/// 100 items has its own block, and one of a few items does not.
#[test]
fn moved_values_are_released_once_after_every_refusal() {
    let program =
        "type G ← ⟨name: String ∥ items: Seq Int ∥ words: Seq String ∥ inner: Map Int (Seq Int)⟩
none() : () → Seq Int ← []
one(x) : Int → Seq Int ← [x]
word(s) : String → Seq String ← [s]
long(n) : Int → Seq Int ← iterate(s ↦ seq.append(s, one(n)), n, none())
push(m, k, n) : Map String G × String × Int → Map String G ←
  g ← c.mapGet(k, m)
  items ← seq.append(g.items, long(3))
  inner ← c.mapUpdate(items[n], o ↦ Some(seq.append(getOr(o, none()), long(4))), g.inner)
  c.mapInsert(k, ⟨g ∥ items: items ∥ words: seq.append(g.words, word(g.name)) ∥ inner: inner⟩, m)
main(k, n) : String × Int → ⟨a: Seq Int ∥ b: Seq String ∥ c: Seq Int ∥ d: Int⟩ ←
  g ← ⟨name: k ∥ items: long(n) ∥ words: word(k) ∥ inner: c.mapFromEntries([(n, long(n))])⟩
  m ← iterate(m ↦ push(m, k, n - 1), 3, c.mapFromEntries([(\"a\", g), (\"b\", g)]))
  end ← c.mapGet(\"a\", m)
  ⟨a: end.items ∥ b: end.words ∥ c: c.mapGet(n, end.inner) ∥ d: length(c.mapGet(\"b\", m).items)⟩
";
    for n in [2, 100] {
        compare_in(
            true,
            &format!("{HEAD}{program}"),
            &["String", "Int"],
            &[
                ("⟨a: ", "Seq Int"),
                (", b: ", "Seq String"),
                (", c: ", "Seq Int"),
                (", d: ", "Int"),
            ],
            "⟩",
            // An absent key, a failure while the value is out, and success.
            &[
                json!(["z", n]),
                json!(["a", 0]),
                json!(["b", n]),
                json!(["a", n]),
            ],
        );
    }
}

/// Rows written in place are released once after every refused allocation:
/// of the rows, of their text and of a nested collection.
#[test]
fn literals_written_in_place_are_released_after_every_refusal() {
    let program = "type Item ← ⟨name: String ∥ tags: Seq String⟩
none() : () → Seq Item ← []
one(name) : String → Seq Item ← [⟨name: name ∥ tags: [name, \"é\"]⟩, ⟨name: \"\" ∥ tags: [name]⟩]
main(names, at) : Seq String × Int → ⟨a: Seq String ∥ b: Int⟩ ←
  items ← fold((all, name) ↦ seq.append(all, one(name)), none(), names)
  ⟨a: items[at].tags ∥ b: length(items)⟩
";
    compare_in(
        true,
        &format!("{HEAD}{program}"),
        &["Seq String", "Int"],
        &[("⟨a: ", "Seq String"), (", b: ", "Int")],
        "⟩",
        &[
            json!([[], 0]),
            json!([["a"], 1]),
            json!([["a", "", "日本"], 4]),
        ],
    );
}

/// Boxes that share their children, and hold texts and collections, are
/// released once after every refused allocation: of a box, and of a copy that
/// goes into it.
#[test]
fn recursive_values_are_released_after_every_refusal() {
    let program =
        "pub type T ← Leaf | Node(T, String, T) | Many(Seq T, ⟨tags: Seq String ∥ next: Option T⟩)
grow(t, s) : T × String → T ←
  match t
    Leaf() → Node(t, s, t)
    Node(Node(_, \"b\", _), a, _) → Many([t, t], ⟨tags: [a, s] ∥ next: Some(t)⟩)
    Node(l, a, _) → Node(t, a, l)
    Many(ts, r) → Many([..ts, t], ⟨r ∥ tags: [..r.tags, s]⟩)
tags(t) : T → Seq String ←
  match t
    Leaf() → []
    Node(Many(_, r), s, _) → [..r.tags, s]
    Node(_, s, _) → [s, s]
    Many(ts, ⟨tags: tags ∥ next: Some(Node(_, s, _))⟩) → [..tags, s]
    Many(ts, r) → r.tags
main(words, at) : Seq String × Int → ⟨a: Seq String ∥ b: Int⟩ ←
  all ← map(w ↦ grow(grow(Leaf(), w), w), words)
  t ← fold((t, w) ↦ grow(t, w), Leaf(), words)
  byWord ← c.mapInsert(\"b\", t, c.mapFromEntries([(\"a\", all[at])]))
  ⟨a: tags(c.mapGet(\"b\", byWord)) ∥ b: length(byWord)⟩
";
    compare_in(
        true,
        &format!("{HEAD}{program}"),
        &["Seq String", "Int"],
        &[("⟨a: ", "Seq String"), (", b: ", "Int")],
        "⟩",
        &[
            json!([[], 0]),
            json!([["a"], 1]),
            json!([["é"], 0]),
            json!([["b", "", "日本", "x"], 2]),
        ],
    );
}

/// A text that a map makes for each row is written into the rows. `kept` holds
/// another owner while that is refused. Matches grow, shrink and are absent,
/// and the last text is too long for the path of short ones.
#[test]
fn texts_replaced_in_place_are_released_after_every_refusal() {
    let program =
        "main(xs, a, b) : Seq String × String × String → ⟨a: Seq String ∥ b: Seq String⟩ ←
  kept ← map(x ↦ f\"{x}{a}\", xs)
  ⟨a: map(x ↦ text.replaceAll(x, a, b), kept) ∥ b: kept⟩
";
    let long = "ab, é".repeat(40);
    compare_in(
        true,
        &format!("use std.text as text\n{HEAD}{program}"),
        &["Seq String", "String", "String"],
        &[("⟨a: ", "Seq String"), (", b: ", "Seq String")],
        "⟩",
        &[
            json!([[], "a", "b"]),
            json!([["a", "", "bab", "éa"], "a", ""]),
            json!([["ab", "x", &long], "ab", "é"]),
            json!([["b", "abab", &long], "b", "longer"]),
        ],
    );
}

/// Mutate every point where an owner or a borrow changes hands. The verifier
/// alone, without running anything, must reject each result.
#[test]
fn verifier_rejects_borrowed_leaked_and_doubly_released_rows() {
    let dir = tempfile::tempdir().unwrap();
    let source = format!(
        "{HEAD}main(s, xs) : String × Seq String → ⟨a: Seq String ∥ b: String ∥ c: Seq String ∥ d: Map String Int⟩ ←\n  t ← words(s)\n  ⟨a: map(w ↦ lower(w), xs) ∥ b: fold((a, b) ↦ lower(b), \"\", t) ∥ c: xs ∥ d: c.mapInsert(s, 1, c.frequencies(t))⟩\n"
    );
    let linked = link(dir.path(), &source);
    linked
        .with_native_tables(|checked, entry| {
            let module: &Module = &checked.ssa();
            let contracts = checked.contracts();
            let name = |id: FunctionId| module.functions[id.0].name.as_str();
            let body = module.functions[entry.0].body.as_ref().unwrap();
            let refused = |altered: Module, what: &str| {
                altered
                    .verify()
                    .unwrap_or_else(|error| panic!("{what}: {error:?}"))
                    .verify_storage(contracts)
                    .err()
                    .unwrap_or_else(|| panic!("{what} was accepted"))
                    .kind
            };
            let mut tried = BTreeSet::new();
            for (at, block) in body.blocks.iter().enumerate() {
                for (index, instruction) in block.instructions.iter().enumerate() {
                    let Op::Call(callee, args) = &instruction.op else {
                        continue;
                    };
                    if !name(*callee).contains("_release_") {
                        continue;
                    }
                    // An owner that loses its only release leaks.
                    let mut altered = module.clone();
                    altered.functions[entry.0].body.as_mut().unwrap().blocks[at]
                        .instructions
                        .remove(index);
                    let kind = refused(altered, "missing release");
                    assert!(
                        matches!(
                            kind,
                            StorageProblem::LeakedOwner(_) | StorageProblem::JoinOwners(_)
                        ),
                        "{kind:?}"
                    );
                    // A second release of the same words is a dead owner.
                    let mut altered = module.clone();
                    altered.functions[entry.0].body.as_mut().unwrap().blocks[at]
                        .instructions
                        .insert(index, instruction.clone());
                    let kind = refused(altered, "double release");
                    assert!(matches!(kind, StorageProblem::DeadBuffer(_)), "{kind:?}");
                    tried.insert(name(*callee));
                    let _ = args;
                }
            }
            assert_eq!(
                tried,
                BTreeSet::from(["nc_rows_release_v1", "nc_utf8_release_v1"])
            );

            // Publishing a caller's loan, or one owner in two fields.
            let returns = body.blocks.iter().position(|block| {
                matches!(block.exit.as_ref().unwrap().term, Terminator::Return(_))
            });
            let returns = returns.unwrap();
            let alter = |change: &dyn Fn(&mut Vec<native_ssa::ValueId>)| {
                let mut altered = module.clone();
                let block = &mut altered.functions[entry.0].body.as_mut().unwrap().blocks[returns];
                let Terminator::Return(values) = &mut block.exit.as_mut().unwrap().term else {
                    unreachable!()
                };
                change(values);
                altered
            };
            let params = &body.blocks[0].params;
            assert_eq!(body.value_types[params[1].1], Type::ROWS);
            for (lane, param) in [(0, 1), (1, 0), (2, 1)] {
                let kind = refused(alter(&|values| values[lane] = params[param]), "loan");
                assert!(matches!(kind, StorageProblem::EscapingView(_)), "{kind:?}");
            }
            let kind = refused(alter(&|values| values[2] = values[0]), "shared owner");
            assert!(
                matches!(kind, StorageProblem::DuplicateTransfer(_)),
                "{kind:?}"
            );
        })
        .unwrap();
}

/// The words of a table's block after its header: cells, then index slots.
fn index(table: &Block, width: usize) -> &[u64] {
    let [address, count] = table.handle();
    if count == 0 {
        return &[];
    }
    let slots = (count as usize * 2).next_power_of_two();
    unsafe {
        let cells = (address as *const u64).add(6);
        std::slice::from_raw_parts(cells.add(count as usize * width), slots)
    }
}

/// Every row has exactly one slot, so a lookup can miss only absent keys.
fn check_index(table: &Block, width: usize) {
    let mut rows: Vec<_> = index(table, width)
        .iter()
        .filter(|&&row| row != 0)
        .collect();
    rows.sort_unstable();
    let count = table.handle()[1];
    assert!(rows.into_iter().copied().eq(1..=count));
}

fn call<const N: usize>(
    helper: unsafe extern "C" fn(*const u64, *mut u64, *mut u64) -> u32,
    args: &[u64],
) -> [u64; N] {
    let mut out = [0; N];
    assert_eq!(
        unsafe { helper(args.as_ptr(), out.as_mut_ptr(), std::ptr::null_mut()) },
        0
    );
    out
}

fn lanes_of(cell: Cell<'_>) -> [u64; 3] {
    match cell {
        Cell::Text("") => [0, 0, 0],
        Cell::Text(text) => [text.as_ptr() as u64, text.len() as u64, 0],
        Cell::Bytes(_) => unreachable!("no table has Bytes keys"),
        Cell::Word(word) => [0, 0, word as u64],
    }
}

/// Long random insert, replace and remove sequences against the production
/// table, checking order, every lookup, the index and order-free equality.
#[test]
fn indexed_tables_follow_production_through_every_change() {
    use crate::composite::scalars::table_storage::{Key, Table};
    const KEYS: usize = 40;
    let texts: Vec<String> = (0..KEYS)
        .map(|n| match n {
            0 => String::new(),
            1..9 => WORDS[n].into(),
            _ => format!("key{}", "x".repeat(n % 7) + &n.to_string()),
        })
        .collect();
    let mut state = 7;
    for [key, value] in [
        [STRING, 1],
        [1, 1],
        [RUNE, 1],
        [1, STRING],
        [STRING, STRING],
        [1, 0],
    ] {
        let schema = key | value << 2;
        let width = |kind| match kind {
            0 => 0,
            STRING => 2,
            _ => 1,
        };
        let width = width(key) + width(value);
        let cell = |kind, n: usize| match kind {
            STRING => Cell::Text(&texts[n]),
            RUNE => Cell::Word(0x3b1 + n as i64),
            1 => Cell::Word((n as i64 - 5) << 32),
            _ => Cell::Word(0),
        };
        let name = |n: usize| match key {
            STRING => Key::String(texts[n].as_str().into()),
            RUNE => Key::Rune(char::from_u32(0x3b1 + n as u32).unwrap()),
            _ => Key::Int(((n as i64 - 5) << 32).into()),
        };
        let empty = || Block::table(schema, 0, std::iter::empty()).unwrap();
        let (mut table, mut model) = (empty(), Table::default());
        for step in 0..600 {
            let at = draw(&mut state, KEYS);
            // Grow for a while, then shrink, so the index crosses its sizes.
            let insert = draw(&mut state, 10) < if step % 200 < 120 { 8 } else { 2 };
            let new = draw(&mut state, KEYS);
            if insert {
                model.insert(name(at), new);
            } else {
                model.remove(&name(at));
            }
            let mut args = table.handle().to_vec();
            args.push(schema);
            args.extend(lanes_of(cell(key, at)));
            args.extend(lanes_of(cell(value, new)));
            args.push(insert.into());
            let [address, count, refused] = call(rows_v1::nc_rows_change_v1, &args);
            assert_eq!(refused, 0);
            let changed = unsafe { Block::admit(schema, true, [address, count]) }.unwrap();
            table = changed;
            check_index(&table, width);
            assert_eq!(table.handle()[1] as usize, model.len());
            let places = |n: usize| model.iter().position(|(key, _)| *key == name(n));
            for (row, (_, &new)) in model.iter().enumerate() {
                assert_eq!(table.cell(row, 1), (value != 0).then(|| cell(value, new)));
            }
            for n in 0..KEYS {
                let mut args = table.handle().to_vec();
                args.extend(lanes_of(cell(key, n)));
                let [row, present] = call(rows_v1::nc_rows_find_v1, &args);
                assert_eq!(
                    (present == 1).then_some(row as usize),
                    places(n),
                    "{key} {step}"
                );
                if present == 1 {
                    assert_eq!(table.cell(row as usize, 0), Some(cell(key, n)));
                }
            }
            if step % 50 == 0 {
                let rows: Vec<_> = (0..model.len())
                    .rev()
                    .map(|row| {
                        [
                            table.cell(row, 0).unwrap(),
                            table.cell(row, 1).unwrap_or(Cell::Word(0)),
                        ]
                    })
                    .collect();
                let reversed = Block::table(schema, rows.len(), rows.into_iter()).unwrap();
                let [address, count, _] = call(rows_v1::nc_rows_copy_v1, &table.handle());
                let copy = unsafe { Block::admit(schema, true, [address, count]) }.unwrap();
                check_index(&copy, width);
                for other in [&reversed, &copy] {
                    let args = [table.handle(), other.handle()].concat();
                    assert_eq!(call(rows_v1::nc_rows_equal_v1, &args), [1]);
                }
            }
        }
    }
}

/// A loop that keeps the previous table copies it for each update. The copies
/// must not collect the texts that all earlier updates replaced (bn-25bgh).
#[test]
fn copied_tables_drop_replaced_texts() {
    const LONG: usize = 1000;
    let schema = 1 | STRING << 2;
    let texts = ["a", "b"].map(|text| text.repeat(LONG));
    let entries = [0, 1].map(|key| [Cell::Word(key), Cell::Text(&texts[0])]);
    let mut table = Block::table(schema, 2, entries.into_iter()).unwrap();
    for step in 0..100 {
        let mut args = table.handle().to_vec();
        args.push(schema);
        args.extend(lanes_of(Cell::Word(step % 2)));
        args.extend(lanes_of(Cell::Text(&texts[step as usize % 2])));
        args.push(1);
        let [address, count, _] = call(rows_v1::nc_rows_change_v1, &args);
        let changed = unsafe { Block::admit(schema, true, [address, count]) }.unwrap();
        let [address, count, _] = call(rows_v1::nc_rows_copy_v1, &changed.handle());
        table = unsafe { Block::admit(schema, true, [address, count]) }.unwrap();
        // The third word of a block is the size of its arena in use.
        let used = unsafe { (address as *const u64).add(2).read() } as usize;
        assert!(used <= 5 * LONG, "{used} bytes after {step} updates");
    }
    for row in 0..2 {
        assert_eq!(table.cell(row, 1), Some(Cell::Text(&texts[row])));
    }
}

/// A table that moves because it got a row still knows how much of its arena was
/// replaced before. Otherwise it would be rewritten later than it should.
#[test]
fn a_table_that_grows_remembers_what_was_replaced() {
    const LONG: usize = 1000;
    let schema = 1 | STRING << 2;
    let text = "a".repeat(LONG);
    let entries = [0, 1].map(|key| [Cell::Word(key), Cell::Text(&text)]);
    let mut table = Block::table(schema, 2, entries.into_iter()).unwrap();
    let mut sizes = vec![];
    // The third row does not fit into the block of two.
    for key in [0, 2, 0, 0, 0, 0] {
        // Update in place: find or add the row, then set its text.
        let mut args = table.handle().to_vec();
        args.extend([0, 0, schema]);
        args.extend(lanes_of(Cell::Word(key)));
        std::mem::forget(table);
        let [address, count, row, refused] = call(rows_v1::nc_rows_place_v1, &args);
        assert_eq!(refused, 0);
        let [start, bytes, _] = lanes_of(Cell::Text(&text));
        // The text is the second lane, and a row has three words.
        let args = [address, count, row, 1, start, bytes, 3, 1];
        assert_eq!(call(rows_v1::nc_rows_set_text_v1, &args), [1]);
        table = unsafe { Block::admit(schema, true, [address, count]) }.unwrap();
        // The third word of a block is the size of its arena in use.
        let used = unsafe { (address as *const u64).add(2).read() } as usize;
        sizes.push(used.next_multiple_of(LONG) / LONG);
    }
    // More than half of seven is waste, and then the three texts are copied.
    assert_eq!(sizes, [3, 4, 5, 6, 7, 4]);
}

/// Sequence equality is ordered whether or not a block carries an index, and
/// table equality is not.
#[test]
fn only_table_equality_ignores_order() {
    let row = |key, value| [Cell::Text(key), Cell::Word(value)];
    let schema = schema("Seq (String, Int)");
    let [a, b, c, other] = [row("é", 1), row("", 2), row("é", 2), row("x", 1)];
    let cases: &[&[_]] = &[
        &[],
        &[a],
        &[a, b],
        &[b, a],
        &[a, a, b],
        &[a, b, b],
        &[c, b],
        &[a, b, other],
    ];
    let distinct = |rows: &[[Cell<'_>; 2]]| {
        (1..rows.len()).all(|n| !rows[..n].iter().any(|r| r[0] == rows[n][0]))
    };
    let blocks = |rows: &[[Cell<'static>; 2]]| {
        let plain = Block::collect(schema, rows.len(), rows.to_vec().into_iter()).unwrap();
        // The entries of a table keep its block, index included.
        let table = distinct(rows)
            .then(|| Block::table(schema, rows.len(), rows.to_vec().into_iter()).unwrap());
        (plain, table)
    };
    for left in cases {
        for right in cases {
            let (a, b) = (blocks(left), blocks(right));
            let args = |a: &Block, b: &Block| [a.handle(), b.handle()].concat();
            for a in [Some(&a.0), a.1.as_ref()].into_iter().flatten() {
                for b in [Some(&b.0), b.1.as_ref()].into_iter().flatten() {
                    let same: [u64; 1] = call(rows_v1::nc_rows_same_v1, &args(a, b));
                    assert_eq!(same, [u64::from(left == right)], "{left:?} {right:?}");
                }
            }
            if let (Some(a), Some(b)) = (&a.1, &b.1) {
                let permuted =
                    left.len() == right.len() && left.iter().all(|row| right.contains(row));
                let equal: [u64; 1] = call(rows_v1::nc_rows_equal_v1, &args(a, b));
                assert_eq!(equal, [u64::from(permuted)], "{left:?} {right:?}");
            }
        }
    }
}

/// Rows of `(Int, Bytes, String)` whose bytes are no text, through every helper
/// that copies, compares or replaces them, against a vector.
#[test]
fn bytes_lanes_follow_a_vector() {
    type Item = (u64, Vec<u8>, &'static str);
    /// Three lanes in five words: each has a kind, its first word and no child.
    static LAYOUT: [[u8; 2]; 11] = [
        [3, 0],
        [5, 0],
        [1, 0],
        [0, 0],
        [0, 0],
        [rows_v1::BYTES as u8, 1],
        [0, 0],
        [0, 0],
        [STRING as u8, 3],
        [0, 0],
        [0, 0],
    ];
    let layout = [LAYOUT.as_ptr() as u64, 22];
    let words = |bytes: &[u8]| match bytes {
        [] => [0, 0],
        bytes => [bytes.as_ptr() as u64, bytes.len() as u64],
    };
    let admit = |[address, count, refused]: [u64; 3]| {
        assert_eq!(refused, 0);
        unsafe { Block::admit(layout[0], false, [address, count]) }.unwrap()
    };
    let check = |block: &Block, model: &[Item]| {
        assert_eq!(block.handle()[1] as usize, model.len());
        for (row, (key, bytes, text)) in model.iter().enumerate() {
            let cells = [0, 1, 2].map(|lane| block.cell(row, lane).unwrap());
            let expected = [
                Cell::Word(*key as i64),
                Cell::Bytes(bytes),
                Cell::Text(text),
            ];
            assert_eq!(cells, expected);
            let mut args = block.handle().to_vec();
            args.extend([row as u64, 1]);
            let lent = call(rows_v1::nc_rows_bytes_v1, &args);
            let [address, count] = words(match cells[1] {
                Cell::Bytes(bytes) => bytes,
                _ => unreachable!(),
            });
            assert_eq!(lent, [address, count, 1]);
        }
    };
    let mut state = 11;
    let mut item = |step: usize| -> Item {
        let size = [0, 1, 7, 8, 9, 300][draw(&mut state, 6)];
        // 0x80 and up in every position, which is never UTF-8.
        let bytes = (0..size).map(|n| 0x80 | (step + n) as u8).collect();
        (step as u64, bytes, WORDS[draw(&mut state, WORDS.len())])
    };
    let mut block = admit(call(
        rows_v1::nc_rows_make_v1,
        &[0, layout[0], layout[1], 0],
    ));
    let mut model: Vec<Item> = Vec::new();
    let mut state = 5;
    for step in 0..400 {
        let new = item(step);
        if model.len() < 3 || draw(&mut state, 3) == 0 {
            let mut args = std::mem::ManuallyDrop::new(block).handle().to_vec();
            args.extend([layout[0], layout[1], 0, 1]);
            block = admit(call(rows_v1::nc_rows_grow_v1, &args));
            let [address, count] = words(&new.1);
            let [text, size] = words(new.2.as_bytes());
            assert!(block.fill(model.len(), &[new.0, address, count, text, size]));
            model.push(new);
        } else {
            // Replace one lane in place.
            let row = draw(&mut state, model.len());
            let mut args = block.handle().to_vec();
            args.extend([row as u64, 1]);
            args.extend(words(&new.1));
            args.extend([5, 1]);
            assert_eq!(call(rows_v1::nc_rows_set_bytes_v1, &args), [1]);
            model[row].1 = new.1;
        }
        check(&block, &model);
        if step % 20 != 0 {
            continue;
        }
        let copy = admit(call(rows_v1::nc_rows_copy_v1, &block.handle()));
        check(&copy, &model);
        let same = |a: &Block, b: &Block| -> [u64; 1] {
            call(rows_v1::nc_rows_same_v1, &[a.handle(), b.handle()].concat())
        };
        assert_eq!(same(&block, &copy), [1]);
        let row = draw(&mut state, model.len());
        let mut other = model[row].1.clone();
        other.push(0xff);
        let mut args = copy.handle().to_vec();
        args.extend([row as u64, 1]);
        args.extend(words(&other));
        args.extend([5, 1]);
        assert_eq!(call(rows_v1::nc_rows_set_bytes_v1, &args), [1]);
        assert_eq!(same(&block, &copy), [0]);

        let mut args = block.handle().to_vec();
        args.extend([1, model.len() as u64]);
        let part = admit(call(rows_v1::nc_rows_slice_v1, &args));
        check(&part, &model[1..]);
        let mask: Vec<u64> = (0..model.len()).map(|row| row as u64 % 2).collect();
        let mut args = block.handle().to_vec();
        args.extend([mask.as_ptr() as u64, mask.len() as u64]);
        let kept = admit(call(rows_v1::nc_rows_filter_v1, &args));
        let odd: Vec<_> = model.iter().skip(1).step_by(2).cloned().collect();
        check(&kept, &odd);
    }

    // A table that replaces its values reclaims the bytes of the old ones.
    let mut table = [0, 0];
    let mut values = vec![Vec::new(); 8];
    for step in 0..2000 {
        let key = step % 8;
        let args = [&table[..], &layout, &[0, 0, 0, key as u64]].concat();
        let [address, count, row, refused] = call(rows_v1::nc_rows_place_v1, &args);
        assert_eq!([row, refused], [key as u64, 0]);
        table = [address, count];
        values[key] = vec![0x80 | step as u8; 100 + key];
        let args = [&table[..], &[row, 1], &words(&values[key]), &[5, 1]].concat();
        assert_eq!(call(rows_v1::nc_rows_set_bytes_v1, &args), [1]);
    }
    let arena = unsafe { (table[0] as *const u64).add(3).read() };
    assert!(arena < 8192, "{arena} bytes hold 828");
    let table = unsafe { Block::admit(layout[0], true, table) }.unwrap();
    for (row, value) in values.iter().enumerate() {
        assert_eq!(table.cell(row, 1), Some(Cell::Bytes(value)));
    }

    // What the provider appends, starting from nothing.
    let mut chunks = Block::collect::<2>(0, 0, std::iter::empty()).unwrap();
    let pieces = [&b"\xff"[..], b"", b"\xc3", b"0123456789"];
    for piece in pieces {
        assert!(chunks.push_bytes(piece));
    }
    for (row, piece) in pieces.iter().enumerate() {
        assert_eq!(chunks.cell(row, 0), Some(Cell::Bytes(piece)));
    }
}

/// Rows and tables that nothing reads again are sorted in place, with texts and
/// collections in them, and in small blocks that hold their own arena.
#[test]
fn sorted_rows_keep_what_they_hold() {
    let texts = |n: usize| -> Vec<String> {
        (0..n)
            .map(|i| WORDS[i * 5 % 9].repeat(i % 4) + &(i * 7 % 23).to_string())
            .collect()
    };
    compare_in(
        true,
        &[HEAD, "main(xs) : Seq String → ⟨g: Seq String ∥ r: Seq String ∥ t: Seq (String, String) ∥ m: Seq (String, Int)⟩ ←
  numbered ← map(i ↦ (xs[i], i), seq.range(0, length(xs)))
  groups ← c.mapEntries(c.multimapFromEntries(numbered))
  sorted ← sortBy(map(entry ↦ entry.0, groups), groups)
  others ← c.mapEntries(c.multimapFromEntries(numbered))
  turned ← reverse(sortBy(map(entry ↦ length(entry.1), others), others))
  pairs ← map(x ↦ (x, f\"{x}{x}\"), xs)
  counted ← c.mapEntries(c.frequencies(xs))
  ⟨g: map(show, sorted) ∥ r: map(show, turned) ∥ t: sortBy(map(pair ↦ 0 - length(pair.1), pairs), pairs) ∥ m: sortBy(map(entry ↦ entry.1, counted), counted)⟩
show(entry: (String, Seq Int)) → String ← fold((text, x) ↦ f\"{text},{x}\", entry.0, entry.1)
"].concat(),
        &["Seq String"],
        &[
            ("⟨g: ", "Seq String"),
            (", r: ", "Seq String"),
            (", t: ", "Seq (String, String)"),
            (", m: ", "Seq (String, Int)"),
        ],
        "⟩",
        &[0, 1, 2, 300, 40, 5].map(|n| json!([texts(n)])),
    );
}

/// Even keys that all share one strong hash are told apart, and an absent one
/// stops.
#[test]
fn colliding_keys_stay_exact() {
    let keys: Vec<u64> = (0..64).map(|n| n * 3).collect();
    let mut index = vec![0; 128];
    let hash = 125; // The run wraps around the end.
    for (row, &key) in keys.iter().enumerate() {
        let free = rows_v1::probe(&index, hash, true, |at| keys[at] == key).unwrap_err();
        index[free.unwrap()] = row as u64 + 1;
    }
    for key in 0..200 {
        let visited = std::cell::Cell::new(0);
        let found = rows_v1::probe(&index, hash, true, |at| {
            visited.set(visited.get() + 1);
            keys[at] == key
        });
        assert_eq!(found.ok(), keys.iter().position(|&old| old == key));
        assert!(visited.get() <= keys.len());
    }
    // With the fast hash, no key lies as far away as that.
    let visited = std::cell::Cell::new(0);
    let found = rows_v1::probe(&index, hash, false, |_| {
        visited.set(visited.get() + 1);
        false
    });
    assert_eq!((found, visited.get()), (Err(None), rows_v1::WALK));
    assert!(rows_v1::probe(&[], hash, false, |_| true).is_err());
}

/// The schema bit of a table that uses the strong hash.
fn is_strong(table: &Block) -> bool {
    unsafe { (table.handle()[0] as *const u64).read() >> 60 & 1 == 1 }
}

/// Texts whose fast hashes name one of a few places in an index of `slots`, as
/// only somebody who knows the random keys can choose them.
fn colliding_texts(count: usize, slots: usize) -> Vec<String> {
    (0u64..)
        .map(|n| format!("key-{n}"))
        .filter(|text| rows_v1::hash(Cell::Text(text), false) as usize & (slots - 1) < 2)
        .take(count)
        .collect()
}

/// Keys chosen to collide move a table to the strong hash, whichever way it is
/// made. It keeps its rows and stays strong as it grows, shrinks and is copied.
#[test]
fn chosen_keys_move_a_table_to_the_strong_hash() {
    const STRINGS: u64 = STRING | 1 << 2; // From String to Int.
    let ordinary: Vec<String> = (0..3).map(|n| format!("few-{n}")).collect();
    for (keys, strong) in [(colliding_texts(300, 1024), true), (ordinary, false)] {
        let rows = || {
            let numbered = keys.iter().zip(0..);
            numbered.map(|(key, n)| [Cell::Text(key), Cell::Word(n)])
        };
        let check = |table: &Block, present: &dyn Fn(usize) -> bool| {
            let view = table.rows();
            for (n, key) in keys.iter().enumerate() {
                let row = view.find(Cell::Text(key));
                assert_eq!(row.is_some(), present(n), "{key}");
                if let Some(row) = row {
                    assert_eq!(table.cell(row, 0), Some(Cell::Text(key)));
                    assert_eq!(table.cell(row, 1), Some(Cell::Word(n as i64)));
                }
            }
            for absent in ["", "key", "key-x"] {
                assert_eq!(view.find(Cell::Text(absent)), None);
            }
        };
        // All at once, also with every key twice.
        let table = Block::table(STRINGS, keys.len(), rows()).unwrap();
        assert_eq!(is_strong(&table), strong);
        check(&table, &|_| true);
        let twice = Block::table(STRINGS, 2 * keys.len(), rows().chain(rows())).unwrap();
        assert_eq!(twice.handle()[1], keys.len() as u64);
        check(&twice, &|_| true);

        // One by one, then a copy of it, then without every third key.
        let mut handle = [0, 0];
        for (n, key) in keys.iter().enumerate() {
            let [k0, k1, _] = lanes_of(Cell::Text(key));
            let args = [handle[0], handle[1], 0, 0, STRINGS, k0, k1, 0];
            let [address, count, row, refused] = call(rows_v1::nc_rows_place_v1, &args);
            assert_eq!((row, refused), (n as u64, 0));
            handle = [address, count];
            let set = [address, count, row, 1, n as u64];
            let [stored] = call(rows_v1::nc_rows_set_word_v1, &set);
            assert_eq!(stored, 1);
        }
        let mut grown = unsafe { Block::admit(STRINGS, true, handle) }.unwrap();
        assert_eq!(is_strong(&grown), strong);
        check(&grown, &|_| true);
        let [address, count, refused] = call(rows_v1::nc_rows_copy_v1, &grown.handle());
        assert_eq!(refused, 0);
        let copy = unsafe { Block::admit(STRINGS, true, [address, count]) }.unwrap();
        assert_eq!(is_strong(&copy), strong);
        check(&copy, &|_| true);
        for key in keys.iter().step_by(3) {
            let [k0, k1, _] = lanes_of(Cell::Text(key));
            let [address, count] = std::mem::ManuallyDrop::new(grown).handle();
            let args = [address, count, k0, k1, 0];
            let [address, count, refused] = call(rows_v1::nc_rows_remove_v1, &args);
            assert_eq!(refused, 0);
            grown = unsafe { Block::admit(STRINGS, true, [address, count]) }.unwrap();
        }
        check(&grown, &|n| n % 3 != 0);
        assert_eq!(is_strong(&grown), strong);
    }
}

/// A join finds its rows when chosen keys move it to the strong hash, and it
/// copies the words of its values as they are, also those of NaN and -0.0.
#[test]
fn joins_of_chosen_keys_keep_every_bit() {
    use crate::native_ssa::launcher::flat::descriptor::{Lane, Row, encode};
    const WORDS: u64 = STRING | 1 << 2; // From String to Int.
    let keys = colliding_texts(200, 512);
    let table = |keys: &[String], value: &dyn Fn(usize) -> u64| {
        let rows = keys.iter().enumerate();
        let rows = rows.map(|(n, key)| [Cell::Text(key), Cell::Word(value(n) as i64)]);
        Block::table(WORDS, keys.len(), rows).unwrap()
    };
    let bits = |n: usize| match n % 3 {
        0 => 0x7ff8_0000_0000_0000 | n as u64,
        1 => (-0.0f64).to_bits(),
        _ => 0.0f64.to_bits(),
    };
    // The left rows in reverse; the right side lacks the last 50 keys.
    let left: Vec<String> = keys.iter().rev().cloned().collect();
    let (left, right) = (table(&left, &|n| n as u64), table(&keys[..150], &bits));
    assert!(is_strong(&left));
    for optional in [false, true] {
        let mut lanes = vec![Lane::Text, Lane::Word];
        lanes.extend(optional.then_some(Lane::Word));
        lanes.push(Lane::F64);
        let (text, entries) = encode(&mut [Row { lanes, key: 1 }]).unwrap();
        let ([a, n], [b, m]) = (left.handle(), right.handle());
        let layout = [text.as_ptr() as u64, text.len() as u64, entries[0] as u64];
        let args = [a, n, b, m, layout[0], layout[1], layout[2], optional.into()];
        let [address, count, refused] = call(rows_v1::nc_rows_match_v1, &args);
        assert_eq!(refused, 0);
        let joined = unsafe { Block::admit(0, false, [address, count]) }.unwrap();
        let word = |value: u64| Some(Cell::Word(value as i64));
        let skipped = if optional { 0 } else { 50 };
        assert_eq!(count, 200 - skipped);
        for row in 0..count as usize {
            let at = row + skipped as usize;
            let key = 199 - at;
            assert_eq!(joined.cell(row, 0), Some(Cell::Text(&keys[key])));
            assert_eq!(joined.cell(row, 1), word(at as u64));
            let found = key < 150;
            if optional {
                assert_eq!(joined.cell(row, 2), word(found.into()));
            }
            let value = if found { bits(key) } else { 0 };
            assert_eq!(joined.cell(row, 2 + usize::from(optional)), word(value));
        }
    }
}

/// Keys that people do use, with patterns that a weak hash would keep, leave a
/// table on its fast hash: none comes near the limit outside tests.
#[test]
fn ordinary_keys_stay_on_the_fast_hash() {
    let slots = 1 << 18;
    let check = |name: &str, hashes: &mut dyn Iterator<Item = u64>| {
        let mut used = vec![false; slots];
        let (mut longest, mut total) = (0, 0);
        for hash in hashes.take(slots / 2) {
            let place = |step: usize| (hash as usize + step) & (slots - 1);
            let walk = (0..slots).find(|&step| !used[place(step)]).unwrap();
            used[place(walk)] = true;
            longest = longest.max(walk);
            total += walk;
        }
        // A random function has a mean of a half, and a longest walk near 30.
        let mean = total as f64 / (slots / 2) as f64;
        assert!(longest < 96 && mean < 0.55, "{name}: {longest}, {mean}");
    };
    let word = |word: i64| rows_v1::hash(Cell::Word(word), false);
    let text = |text: String| rows_v1::hash(Cell::Text(&text), false);
    for shift in [0, 1, 3, 8, 15, 20, 32, 45] {
        let name = format!("numbers shifted by {shift}");
        check(&name, &mut (0i64..).map(|n| word(n << shift)));
    }
    let fractions = (0i64..).map(|n| (n as f64 / 8.0).to_bits());
    check("fractions", &mut fractions.map(|bits| word(bits as i64)));
    type Write = fn(i64) -> String;
    let texts: [(&str, Write); 6] = [
        ("numbers", |n| n.to_string()),
        ("names", |n| format!("group-{n}")),
        ("padded", |n| format!("{n:032}")),
        ("before a long end", |n| format!("{n:08}{}", "x".repeat(40))),
        ("after a long start", |n| format!("{}{n}", "x".repeat(43))),
        ("lengths", |n| {
            "\0".repeat(n as usize % 4) + &format!("{:x}", n / 4)
        }),
    ];
    for (name, write) in texts {
        check(name, &mut (0..).map(|n| text(write(n))));
    }
    // Lengths and last bytes that differ in the same bits.
    let mut short = std::collections::HashSet::new();
    for len in 1..8u8 {
        let mut key = vec![0; len.into()];
        key[usize::from(len) - 1] = 0x40 ^ len;
        assert!(short.insert(rows_v1::hash(Cell::Bytes(&key), false)));
    }
}

/// A lookup visits at most one run of used slots. Keys chosen to collide
/// under a weak hash still leave only short runs.
#[test]
fn patterned_keys_leave_short_probe_runs() {
    let count = 1 << 14; // Exactly half the slots, the fullest an index gets.
    for stride in [1, 1 << 15, 1 << 32, 1 << 49] {
        let rows = (0..count as i64).map(|n| [Cell::Word(n * stride), Cell::Word(0)]);
        let table = Block::table(1, count, rows).unwrap();
        check_index(&table, 1);
        let slots = index(&table, 1);
        assert_eq!(slots.len(), 2 * count);
        let longest = slots
            .split(|&row| row == 0)
            .map(<[u64]>::len)
            .max()
            .unwrap();
        assert!(longest < 512, "stride {stride}: a run of {longest}");
    }
}

#[test]
fn int_tables_share_the_structured_publication() {
    compare(
        "main(xs, k) : Seq Int × Int → ⟨m: Map Int Int ∥ s: Set Int ∥ e: Seq (Int, Int) ∥ o: Option (Map Int Int) ∥ n: Int⟩ ←\n  m ← frequencies(xs)\n  more ← mapInsert(k, 7, m)\n  ⟨m: m ∥ s: setFromItems(xs) ∥ e: mapEntries(more) ∥ o: if k > 0 then Some(more) else None() ∥ n: mapGet(2, m)⟩\n",
        &["Seq Int", "Int"],
        &[
            ("⟨m: ", "Map Int Int"),
            (", s: ", "Set Int"),
            (", e: ", "Seq (Int, Int)"),
            (", o: ", "?Map Int Int"),
            (", n: ", "Int"),
        ],
        "⟩",
        &[
            json!([[], 1]),
            json!([[2, 5, 2], 0]),
            json!([[1], 0]),
            json!([[2, 5, 2, 1], 5]),
        ],
    );
}

/// A table of one word or String is built lane by lane if its entries have
/// another layout, but is searched by cell. Both must hash alike, with the fast
/// hash and with the strong one.
#[test]
fn tables_built_by_lanes_are_searched_by_cell() {
    type Helper = unsafe extern "C" fn(*const u64, *mut u64, *mut u64) -> u32;
    const INT: u64 = 1;
    let mut strong = [0, 0];
    for count in [1usize, 2, 7, 300, 20_000] {
        let numbers = (0..count as i64).map(|n| n.wrapping_mul(7919) - 5);
        let words: Vec<i64> = numbers.collect();
        let texts: Vec<String> = words.iter().map(|word| format!("key {word}")).collect();
        let rows = texts.iter().map(|text| [Cell::Text(text), Cell::Word(0)]);
        let rows = Block::table(STRING, count, rows).unwrap();
        let [address, items] = rows.handle();
        let bare = [words.as_ptr() as u64, count as u64, 0, 0];
        let texts_of = [address, items, 0, 0];
        let made: [(Helper, [u64; 4], u64); 4] = [
            (rows_v1::nc_rows_index_span_v1, bare, INT),
            (rows_v1::nc_rows_count_span_v1, bare, INT | INT << 2),
            (rows_v1::nc_rows_index_v1, texts_of, STRING),
            (rows_v1::nc_rows_count_v1, texts_of, STRING | INT << 2),
        ];
        for (at, (helper, [a, b, c, d], schema)) in made.into_iter().enumerate() {
            let [address, rows, refused] = call(helper, &[a, b, c, d, schema]);
            assert_eq!((rows, refused), (count as u64, 0));
            let table = unsafe { Block::admit(schema, true, [address, rows]) }.unwrap();
            strong[usize::from(is_strong(&table))] += 1;
            for (row, (word, text)) in words.iter().zip(&texts).enumerate() {
                let key = if at < 2 {
                    Cell::Word(*word)
                } else {
                    Cell::Text(text)
                };
                assert_eq!(table.rows().find(key), Some(row), "{key:?} of {count}");
            }
        }
    }
    assert!(strong.iter().all(|&tables| tables > 0), "{strong:?}");
}
