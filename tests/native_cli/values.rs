//! Variants, Result and Option as values, inputs, results and fields.
//! `native-values.json` holds the differential programs; every failure after
//! the first constructor happens while some payload is owned.
use super::{TESSERA, call, flat, fs, success};
use std::{path::Path, process::Command};

/// Programs that are also built with stock Rust, which takes most of the time.
const STOCK: &[&str] = &[
    "nested-variant",
    "guards",
    "propagate",
    "deep-in",
    "fold-variant-state",
    "collections-inside",
];

/// Three distinct values of every field kind, as JSON.
const FIELDS: [(&str, [&str; 3]); 3] = [
    ("Int", ["7", "-1", "3"]),
    ("Rune", ["\"é\"", "\"b\"", "\"🦀\""]),
    ("String", ["\"é\"", "\"\"", "\"ab\""]),
];

/// The three collections of one element kind behind every wrapper: a sequence
/// `{s}`, a table `{t}`, and the table's entries, which may share its block.
const MATRIX: &str = "use std.collections as c
pub opaque type O ← Hide({s}, {t})
type V ← Nil() | Many({s}) | Other(String, {s}) | Held({t})
ok(x) : {s} → Result ({s}) ({t}) ← Ok(x)
err(x) : {t} → Result ({s}) ({t}) ← Err(x)
table(x) : {s} → {t} ← c.{from}(x)
items(x) : {t} → {s} ← c.{items}(x)
";

/// Every equality. Entries that share a block with an index are compared with
/// each other and with a plain sequence; reordering equates only tables.
const EQUAL: &str = "seqs(x, y) : {s} × {s} → (Bool, Bool, Bool, Bool, Bool, Bool, Bool) ←
  (x = y, Some(x) = Some(y), (x, 1) ≠ (y, 1), ⟨k: x⟩ = ⟨k: y⟩, ok(x) = ok(y), Many(x) = Many(y), Some((Other(\"\", x), Some(x))) ≠ Some((Other(\"\", y), Some(y))))
tables(x, y) : {t} × {t} → (Bool, Bool, Bool, Bool, Bool, Bool, Bool) ←
  (x = y, Some(x) = Some(y), (x, 1) ≠ (y, 1), ⟨k: x⟩ = ⟨k: y⟩, err(x) = err(y), Held(x) = Held(y), Some((Held(x), Some(x))) ≠ Some((Held(y), Some(y))))
main(a, b) : {s} × {s} → ((Bool, Bool, Bool, Bool, Bool, Bool, Bool), (Bool, Bool, Bool, Bool, Bool, Bool, Bool), (Bool, Bool, Bool, Bool, Bool, Bool, Bool), (Bool, Bool, Bool, Bool, Bool, Bool, Bool), (Bool, Bool), Int) ←
  m ← table(a)
  n ← table(b)
  guard ← match (Many(a), Some(items(n)))
    (Many(x), Some(y)) if x = y → 0
    (Many(x), Some(y)) if Some(table(x)) = Some(table(y)) → 1
    _ → 2
  (seqs(a, b), tables(m, n), seqs(items(m), items(n)), seqs(items(m), b), (Hide(a, m) = Hide(b, n), Hide(a, m) = Hide(a, n)), guard)
";

/// Every other use: branches, loops, patterns, reads, updates after a share
/// and publication of each payload.
const FLOW: &str = "keep(x, n) : {s} × Int → V ←
  t ← table(x)
  if n = 0 then Many(x) else if n = 1 then Many(items(t)) else if n = 2 then Held(t) else if n = 3 then Other(\"k\", items(t)) else Nil()
turn(v, k) : V × Int → V ← match v
  Many(x) if length(x) > k → Other(\"cut\", {cut})
  Many(x) → Held(table(x))
  Held(t) → Many(items(t))
  Other(s, x) → Many(x)
  Nil → Nil()
seen(v) : V → (Int, Option ({s})) ← match v
  Many(x) → (length(x), Some(x))
  Held(t) → (length(items(t)), Some(items(t)))
  Other(s, x) → (length(s), Some(x))
  Nil → (-1, None())
key(x) : {s} → {k} ← match x[0]
  {first} → k
put(t, x) : {t} × {i} → {t} ← match x
  {first} → {put}
main(a, b, n, ks) : {s} × {s} × Int × Seq Int → (V, V, (Int, Option ({s})), {t}, {s}, {t}, {s}, String, {i}) ←
  m ← table(a)
  held ← items(m)
  next ← {update}
  last ← fold(turn, keep(a, n), ks)
  (last, keep(b, n), seen(last), m, held, next, items(next), c.serializeSorted(next), held[n])
";

/// Both programs for every admitted element kind.
fn matrix() -> Vec<(String, String, Vec<String>)> {
    let mut items: Vec<_> = FIELDS
        .iter()
        .map(|(kind, values)| (kind.to_string(), None, values.map(String::from)))
        .collect();
    for (key, k) in FIELDS {
        for (value, v) in FIELDS {
            let pair = |a, b| format!("[{},{}]", k[a], v[b]);
            // The last two agree on their key only.
            let values = [pair(0, 0), pair(1, 1), pair(0, 1)];
            items.push((format!("({key}, {value})"), Some((key, value)), values));
        }
    }
    let mut programs = Vec::new();
    for (item, pair, [a, b, c]) in items {
        let table = pair.map_or(format!("Set {item}"), |(k, v)| format!("Map {k} {v}"));
        let [from, entries, update] = if pair.is_some() {
            [
                "mapFromEntries",
                "mapEntries",
                "fold(put, c.mapRemove(key(held), m), b)",
            ]
        } else {
            [
                "setFromItems",
                "setItems",
                "fold(put, c.setRemove(key(held), m), b)",
            ]
        };
        let fill = |source: &str| {
            [MATRIX, source]
                .concat()
                .replace("{s}", &format!("Seq {item}"))
                .replace("{t}", &table)
                .replace("{i}", &item)
                .replace("{k}", pair.map_or(&item, |(key, _)| key))
                .replace("{first}", if pair.is_some() { "(k, v)" } else { "k" })
                .replace(
                    "{put}",
                    if pair.is_some() {
                        "c.mapInsert(k, v, t)"
                    } else {
                        "c.setInsert(k, t)"
                    },
                )
                // Slices of Int pairs are refused.
                .replace(
                    "{cut}",
                    if item == "(Int, Int)" {
                        "x"
                    } else {
                        "slice(k, length(x), x)"
                    },
                )
                .replace("{from}", from)
                .replace("{items}", entries)
                .replace("{update}", update)
        };
        // Empty, equal, reordered, repeated and prefix sequences.
        let rows: [&[&String]; 6] = [&[], &[&a], &[&a, &b], &[&b, &a], &[&a, &a, &b], &[&c, &b]];
        let rows = rows.map(|row| {
            let row: Vec<_> = row.iter().map(|item| item.as_str()).collect();
            format!("[{}]", row.join(","))
        });
        let pairs = rows.iter().flat_map(|a| rows.iter().map(move |b| (a, b)));
        let equal = pairs.map(|(a, b)| format!("[{a},{b}]")).collect();
        let flow = (0..5).flat_map(|n| {
            let turns = ["[]", "[0]", "[1,0]", "[9,0,1]"];
            let rows = &rows;
            (0..4).map(move |at| {
                let (a, b) = (&rows[(n + 2 * at) % 6], &rows[(n + at + 3) % 6]);
                format!("[{a},{b},{},{}]", n % 5, turns[at])
            })
        });
        let name: String = item.chars().filter(char::is_ascii_alphabetic).collect();
        programs.push((format!("equal-{name}"), fill(EQUAL), equal));
        programs.push((format!("flow-{name}"), fill(FLOW), flow.collect()));
    }
    programs
}

fn program(name: &str, source: &str, root: &Path) -> std::path::PathBuf {
    let path = root.join(format!("{name}.tes"));
    fs::write(&path, source).unwrap();
    path
}

/// One program for each element kind and direction, so no pair of a kind, a
/// wrapper and a use depends on someone writing it down.
pub fn verify_matrix(
    root: &Path,
    backend: &str,
    tools: &Path,
    build: &flat::Build<'_>,
    part: &str,
) {
    let matrix = matrix();
    let cases: Vec<_> = matrix
        .iter()
        .filter(|(name, ..)| name.starts_with(part))
        .map(|(name, source, inputs)| ((name.as_str(), source.as_str(), &inputs[..]), false))
        .collect();
    flat::compare(root, backend, tools, build, &cases);
}

pub fn verify(root: &Path, backend: &str, tools: &Path, build: &flat::Build<'_>) {
    let fixtures: Vec<serde_json::Value> =
        serde_json::from_str(include_str!("../fixtures/native-values.json")).unwrap();
    let fixtures: Vec<_> = fixtures
        .iter()
        .map(|fixture| {
            let inputs: Vec<_> = fixture["inputs"]
                .as_array()
                .unwrap()
                .iter()
                .map(|input| input.as_str().unwrap())
                .collect();
            let text = |key: &str| fixture[key].as_str().unwrap();
            (text("name"), text("source"), inputs)
        })
        .collect();
    let cases: Vec<_> = fixtures
        .iter()
        .map(|(name, source, inputs)| ((*name, *source, &inputs[..]), STOCK.contains(name)))
        .collect();
    assert_eq!(cases.iter().filter(|case| case.1).count(), STOCK.len());
    flat::compare(root, backend, tools, build, &cases);

    older_package(
        root,
        backend,
        tools,
        ("flat-values", "variants, Result and nested values"),
        // A variant result, a nested input, and an extent in a diagnostic.
        &["nested-variant", "deep-in", "vector-extents"],
        "main(xs, s) : Seq Int × String → (Int, String) ← (length(xs), s)\n",
        "⟨result: (2, \"é\")⟩\n",
    );
    // An older launcher would not compare the lengths that share a name.
    let missing = "does not advertise arguments with a named extent";
    let shared = "main(a, b, s) : Vec Int n × Vec Int n × String → Int ← sum(a) + sum(b)\n";
    let field = "main(a, r) : Vec Int n × ⟨v: Vec Int n ∥ s: String⟩ → Int ← sum(a)\n";
    let effects = "use std.io (printOrFail)\nmain(a, b, s) : Vec Int n × Vec Int n × String → Int ←\n  printOrFail(s)\n  sum(a) + sum(b)\n";
    let once = "main(a, s) : Vec Int n × String → Int ← sum(a)\n";
    let unnamed = "main(a, b, s) : Vec Int _ × Vec Int 1 × String → Int ← sum(a) + sum(b)\n";
    let programs = [
        ("shared", shared, "", missing),
        ("field", field, "", missing),
        ("effects", effects, "native-effects", missing),
        ("once", once, "", missing),
        ("unnamed", unnamed, "", ""),
    ];
    super::bytes::older_package(root, backend, tools, "named-extents", &programs);
    // It would not decode the layouts of these arguments.
    let missing = "does not advertise arrays of elements other than Int as arguments";
    let programs = [
        (
            "bools",
            "main(a, s) : Vec Bool _ × String → Int ← length(a)\n",
            "",
            missing,
        ),
        (
            "texts",
            "main(r) : ⟨t: Vec String 2 ∥ s: String⟩ → Int ← length(r.t)\n",
            "",
            missing,
        ),
        (
            "option",
            "main(r, s) : Option (Vec F32 1) × String → String ← s\n",
            "",
            missing,
        ),
        (
            "ints",
            "main(a, xs, s) : Vec Int _ × Seq Bool × String → Int ← length(a)\n",
            "",
            "",
        ),
        // A result has the layout of a Seq.
        (
            "results",
            "main(k, s) : Int × String → (Vec Bool 1, Vec String 1) ← ([k > 0], [s])\n",
            "",
            "",
        ),
    ];
    super::bytes::older_package(root, backend, tools, "flat-dense", &programs);
    // It would not decode the layout of a matrix, and its record of a failure
    // is too short for the message of a ragged literal.
    let missing = "does not advertise arrays of rank two or more and their diagnostics";
    let programs = [
        (
            "argument",
            "main(m, s) : Matrix Int _ _ × String → Int ← length(m)\n",
            "",
            missing,
        ),
        (
            "result",
            "main(k, s) : Int × String → (Matrix Int 1 1, String) ← ([[k]], s)\n",
            "",
            missing,
        ),
        (
            "ragged",
            "main(a, b, s) : Seq Int × Vec Int _ × String → Int ← length([b, [length(a)]])\n",
            "",
            missing,
        ),
        (
            "ragged-effects",
            "use std.io (printOrFail)\nmain(b, s) : Vec Int _ × String → Int ←\n  printOrFail(s)\n  length([b, [1]])\n",
            "native-effects",
            missing,
        ),
        // Neither the launcher nor a failure sees this matrix.
        (
            "inside",
            "main(k, s) : Int × String → Int ← [[k, 1], [2, 3]][1][k]\n",
            "",
            "",
        ),
        (
            "vector",
            "main(a, s) : Vec Bool 2 × String → (Vec Bool 2, String) ← (a, s)\n",
            "",
            "",
        ),
    ];
    super::bytes::older_package(root, backend, tools, "flat-shapes", &programs);
}

/// A package from before a feature cannot decode its layouts, or lacks its
/// helpers. It refuses those programs before a link, and still serves `plain`.
pub fn older_package(
    root: &Path,
    backend: &str,
    tools: &Path,
    (feature, description): (&str, &str),
    missing: &[&str],
    plain: &str,
    expected: &str,
) {
    let runtime = root.join("runtime");
    let older = root.join(format!("{backend}-before-{feature}-runtime"));
    let request = root.join(format!("without-{feature}.json"));
    let without = |path: &Path| {
        let mut value: serde_json::Value =
            serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        let features = value["identity"]["features"].as_array_mut().unwrap();
        let count = features.len();
        features.retain(|name| name != feature);
        assert_eq!(features.len() + 1, count, "{path:?}");
        value
    };
    let requirement = without(&root.join("requirement.json"));
    fs::write(&request, requirement.to_string()).unwrap();
    let manifest = without(&runtime.join("runtime-manifest.json"));
    fs::create_dir(&older).unwrap();
    let helpers = manifest["tools"].as_object();
    let components = manifest["components"].as_object().unwrap().iter();
    for (_, component) in components.chain(helpers.into_iter().flatten()) {
        let file = component["file"].as_str().unwrap();
        fs::hard_link(runtime.join(file), older.join(file)).unwrap();
    }
    fs::write(older.join("runtime-manifest.json"), manifest.to_string()).unwrap();

    let scratch = root.join(format!("{backend}-{feature}-missing"));
    fs::create_dir(&scratch).unwrap();
    let output = scratch.join("app");
    let compile = |source: &Path, request: &Path| {
        Command::new(TESSERA)
            .arg("build")
            .arg(source)
            .args(["--backend", backend, "--runtime-dir"])
            .arg(&older)
            .arg("--runtime-requirement")
            .arg(request)
            .arg("-o")
            .arg(&output)
            .env("PATH", tools)
            .output()
            .unwrap()
    };
    let current = root.join("requirement.json");
    let message = format!("does not advertise {description}");
    let refusals = missing.iter().map(|name| (name, &request, &*message));
    let mismatch = (&missing[0], &current, "runtime features mismatch");
    for (name, request, message) in refusals.chain([mismatch]) {
        let failed = compile(&root.join(format!("{name}.tes")), request);
        assert!(!failed.status.success() && failed.stdout.is_empty());
        let written: Vec<_> = fs::read_dir(&scratch).unwrap().collect();
        assert!(written.is_empty(), "{name}: {written:?}");
        let stderr = String::from_utf8_lossy(&failed.stderr);
        assert!(stderr.contains(message), "{name}: {stderr}");
    }
    let plain = program(&format!("{feature}-plain"), plain, root);
    success(&compile(&plain, &request));
    let run = call(&mut Command::new(&output), tools, "[[7,-3],\"é\"]");
    assert_eq!(run.stdout, expected.as_bytes());
}
