//! Random keys in packaged native programs and in programs built with Rust
//! (bn-285ug).
#![cfg(all(
    feature = "native-cranelift",
    target_os = "linux",
    target_env = "gnu",
    target_arch = "x86_64"
))]

#[path = "../runtime/native_cpu/random_keys.rs"]
mod keys;
#[path = "support/packaged.rs"]
mod packaged;

use packaged::Packaged;
use serde_json::Value;
use std::process::Output;
use tessera::random::{Key, Label};

const NAME: &str = r#""philox4x32-10/1""#;

fn key(seed: &str, path: &str) -> String {
    format!(r#"{{"generator":{NAME},"seed":{seed},"path":{path}}}"#)
}

/// What serde reads, and the same from the reader of the native launcher.
fn read(text: &str) -> (Option<Key>, Option<Vec<u8>>) {
    let value: Value = serde_json::from_str(text).unwrap_or_else(|why| panic!("{text}: {why}"));
    (
        serde_json::from_value(value.clone()).ok(),
        keys::read(&value),
    )
}

/// A sample of each kind of JSON that a larger generated comparison covered.
#[test]
fn both_readers_take_the_same_keys() {
    let max = u64::MAX.to_string();
    let taken = [
        key("0", "[]"),
        key(&max, "[]"),
        key("9223372036854775808", "[]"),
        key(
            "1",
            r#"[{"int":-9223372036854775808},{"int":9223372036854775807}]"#,
        ),
        key(
            "1",
            r#"[{"text":""},{"text":"é"},{"text":"\u00e9"},{"text":"int"}]"#,
        ),
        key(
            "1",
            r#"[{"text":"\"\\\/\b\f\n\r\t\u0000\u001f\u007f\u2028"}]"#,
        ),
        key("1", r#"[{"text":"🙂"},{"text":"\ud83d\ude42"},{"int":0}]"#),
        // The fields as an array, and in another order.
        format!(r#"[{NAME},7,[{{"int":1}}]]"#),
        format!(r#"{{"path":[],"seed":7,"generator":{NAME}}}"#),
        // The last of a repeated field counts.
        format!(r#"{{"seed":7.0,"generator":{NAME},"seed":8,"path":[]}}"#),
        format!(r#"{{"path":[{{"int":1}}],"seed":7,"path":[],"generator":{NAME}}}"#),
        key("1", r#"[{"int":"no","int":2}]"#),
        format!(r#"{{"generator":{{{NAME}:null}},"seed":7,"path":[]}}"#),
        format!(r#"[{{{NAME}:null}},7,[]]"#),
    ];
    let mut encodings = Vec::new();
    for text in &taken {
        let (Some(key), Some(bytes)) = read(text) else {
            panic!("refused {text}");
        };
        let printed = keys::print(&bytes).unwrap();
        assert_eq!(printed, serde_json::to_string(&key).unwrap(), "{text}");
        let (seed, labels) = keys::parts(&bytes).unwrap();
        let derived = labels.iter().fold(Key::new(seed), |key, label| {
            key.derive(match label {
                keys::Label::Int(label) => Label::Int(*label),
                keys::Label::Text(label) => Label::Text(label.to_string()),
            })
        });
        assert_eq!(derived, key, "{text}");
        encodings.push((key, bytes));
    }
    for (a, left) in &encodings {
        for (b, right) in &encodings {
            assert_eq!(a == b, left == right, "{a:?} {b:?}");
        }
    }
    let refused = [
        "null".into(),
        "7".into(),
        NAME.into(),
        "[]".into(),
        "{}".into(),
        // Fields that are missing, unknown or too many.
        format!("[{NAME},7]"),
        format!("[{NAME},7,[],[]]"),
        format!(r#"{{"generator":{NAME},"seed":7}}"#),
        format!(r#"{{"generator":{NAME},"seed":7,"path":[],"x":1}}"#),
        format!(r#"{{"generator":{NAME},"Seed":7,"path":[]}}"#),
        // Other generators.
        r#"{"generator":"philox4x32-10/2","seed":7,"path":[]}"#.into(),
        r#"{"generator":"PhiloxV1","seed":7,"path":[]}"#.into(),
        r#"{"generator":null,"seed":7,"path":[]}"#.into(),
        format!(r#"{{"generator":{{{NAME}:[]}},"seed":7,"path":[]}}"#),
        format!(r#"{{"generator":{{{NAME}:null,"x":null}},"seed":7,"path":[]}}"#),
        // Seeds.
        key("7.0", "[]"),
        key("7e0", "[]"),
        key("-0", "[]"),
        key("-1", "[]"),
        key("18446744073709551616", "[]"),
        key(r#""7""#, "[]"),
        key("null", "[]"),
        format!(r#"{{"seed":8,"generator":{NAME},"seed":7.0,"path":[]}}"#),
        // Paths and labels.
        key("7", "null"),
        key("7", "{}"),
        key("7", r#"{"int":1}"#),
        key("7", "[1]"),
        key("7", r#"["int"]"#),
        key("7", "[[]]"),
        key("7", "[{}]"),
        key("7", r#"[["int",1]]"#),
        key("7", r#"[{"int":1,"text":"a"}]"#),
        key("7", r#"[{"int":1,"x":2}]"#),
        key("7", r#"[{"Int":1}]"#),
        key("7", r#"[{"int":1.0}]"#),
        key("7", r#"[{"int":"1"}]"#),
        key("7", r#"[{"int":9223372036854775808}]"#),
        key("7", r#"[{"text":1}]"#),
        key("7", r#"[{"text":null}]"#),
        key("7", r#"[{"int":1},{"int":2,"int":"no"}]"#),
    ];
    for text in &refused {
        assert_eq!(read(text), (None, None), "{text}");
    }
}

fn succeeded(runs: &[Output]) -> usize {
    runs.iter().filter(|run| run.status.success()).count()
}

const USE: &str = "use std.random (Key, derive, uniformInt, uniformIntAt)\n";

/// A refused argument names where it is.
#[test]
fn keys_enter_and_leave_as_json() {
    let packaged = Packaged::new();
    let source = format!(
        "{USE}main(root, label) : Key × String → (Key, Int, String) ←
  child ← derive(root, label)
  (child, uniformInt(child, 0, 100), label)
"
    );
    let label = r#"[{"text":"a\u0001\"é"},{"int":-1}]"#;
    let good = [
        key("7", "[]"),
        key("18446744073709551615", label),
        format!(r#"[{NAME},7,{label}]"#),
        format!(r#"{{"seed":3,"path":[],"generator":{{{NAME}:null}},"seed":4}}"#),
    ];
    let bad = [
        key("7.0", "[]"),
        key("7", r#"[{"int":1,"text":"a"}]"#),
        format!(r#"{{"generator":{NAME},"seed":7,"path":[],"x":1}}"#),
        "[]".into(),
        "null".into(),
    ];
    let inputs: Vec<_> = (good.iter().chain(&bad))
        .map(|key| format!(r#"[{key},"b\\"]"#))
        .collect();
    let cases: Vec<_> = inputs.iter().map(|input| ("", input.as_str())).collect();
    let runs = packaged.compare(&packaged.program("entry", &source), &cases);
    assert_eq!(succeeded(&runs), good.len(), "{runs:?}");
    for run in &runs[good.len()..] {
        let message = &packaged::diagnostic(run)["message"];
        assert!(
            message
                .as_str()
                .unwrap()
                .ends_with("argument 1: expected RandomKey"),
            "{message}"
        );
    }
    // One result, without a name or a structure around it.
    let source = format!("{USE}main(root, label) : Key × Int → Key ← derive(root, label)\n");
    let input = format!("[{},-9223372036854775808]", key("7", label));
    let runs = packaged.compare(&packaged.program("single", &source), &[("", &input)]);
    assert_eq!(succeeded(&runs), 1, "{runs:?}");
}

/// A negative index comes before an empty range.
#[test]
fn draws_and_their_failures_match() {
    let packaged = Packaged::new();
    let source = format!(
        "{USE}main(root, lower, upper, index) : Key × Int × Int × Int → (Int, Int) ←
  drawn ← uniformIntAt(root, lower, upper, index)
  (drawn, uniformInt(root, lower, upper))
"
    );
    let (min, max) = (i64::MIN, i64::MAX);
    let good = [
        (0, 100, 0),
        (0, 100, 1),
        (-3, -2, 5),
        (min, max, 0),
        (min, max, max),
        (min, min + 1, 1 << 40),
        (0, max, 7),
        (-(1 << 62), 1 << 62, 3),
    ];
    let bad = [
        (0, 100, -1, "random index must be nonnegative"),
        (1, 0, min, "random index must be nonnegative"),
        (0, 0, 0, "uniform-i64 needs lower < upper"),
        (max, min, max, "uniform-i64 needs lower < upper"),
    ];
    let root = key("42", r#"[{"text":"batch"},{"int":17}]"#);
    let inputs: Vec<_> = (good.into_iter())
        .chain(bad.map(|(lower, upper, index, _)| (lower, upper, index)))
        .map(|(lower, upper, index)| format!("[{root},{lower},{upper},{index}]"))
        .collect();
    let cases: Vec<_> = inputs.iter().map(|input| ("", input.as_str())).collect();
    let runs = packaged.compare(&packaged.program("draw", &source), &cases);
    assert_eq!(succeeded(&runs), good.len(), "{runs:?}");
    for (run, (.., why)) in runs[good.len()..].iter().zip(bad) {
        let failure = packaged::diagnostic(run);
        assert!(
            failure["message"].as_str().unwrap().ends_with(why),
            "{failure}"
        );
        assert_eq!(failure["operation"], "randomInt");
    }
}

/// Keys are equal when their labels are, however they were made.
#[test]
fn equality_follows_the_labels() {
    let packaged = Packaged::new();
    let source = format!("{USE}main(a, b, text, n) : Key × Key × String × Int → (Bool, Bool, Bool, Bool, Bool) ←
  (a = b, derive(a, text) = b, derive(derive(a, text), n) = b, derive(derive(a, n), text) = b, derive(a, text) ≠ derive(b, text))
");
    let path = |labels: &str| key("7", &format!("[{labels}]"));
    let (text, int) = (r#"{"text":"\u0000"}"#, r#"{"int":0}"#);
    let others = [
        path(""),
        path(text),
        path(&format!("{text},{int}")),
        path(&format!("{int},{text}")),
        // The same label by another spelling, and the other type.
        format!(r#"[{{{NAME}:null}},7,[{{"text":"{}"}}]]"#, "\\u0000"),
        path(r#"{"text":"0"}"#),
        key("8", "[]"),
    ];
    let inputs = others.map(|other| format!(r#"[{},{other},"\u0000",0]"#, path("")));
    let cases: Vec<_> = inputs.iter().map(|input| ("", input.as_str())).collect();
    let runs = packaged.compare(&packaged.program("equal", &source), &cases);
    let shown = runs.iter().map(|run| {
        let text = String::from_utf8(run.stdout.clone()).unwrap();
        let text = text
            .trim()
            .trim_start_matches("⟨result: (")
            .trim_end_matches(")⟩");
        text.split(", ")
            .map(|shown| shown == "true")
            .collect::<Vec<_>>()
    });
    let rows = [
        [true, false, false, false, false],
        [false, true, false, false, true],
        [false, false, true, false, true],
        [false, false, false, true, true],
        [false, true, false, false, true],
        [false, false, false, false, true],
        [false, false, false, false, true],
    ];
    assert_eq!(shown.collect::<Vec<_>>(), rows);
}

/// A key has the storage of Bytes, but is never taken for them.
#[test]
fn keys_beside_bytes_keep_their_type() {
    let packaged = Packaged::new();
    let source = format!("{USE}type Pair ← ⟨key: Key ∥ raw: Bytes ∥ name: String⟩
type Held ← Raw(Bytes) | Drawn(Key, Int) | Neither
swap(p) : Pair → Pair ←
  ⟨key: derive(p.key, p.name) ∥ raw: encodeUtf8(p.name) ∥ name: p.name⟩
hold(p) : Pair → Held ←
  if length(p.raw) = 0 then Neither else if length(p.raw) = 1 then Raw(p.raw) else Drawn(p.key, uniformInt(p.key, 0, 9))
main(pairs, both, chosen) : Seq Pair × (Bytes, Key) × Option Key → (Seq Pair, Seq (Bytes, Key), Seq Held, Option Key, Bool, Seq Key, Seq Bytes) ←
  (map(swap, pairs), map(p ↦ (p.raw, p.key), pairs), map(hold, pairs), chosen, chosen = Some(both.1), map(p ↦ p.key, pairs), map(p ↦ p.raw, pairs))
");
    let a = key("7", r#"[{"text":"a"}]"#);
    let b = key("8", "[]");
    let pair = |key: &str, raw: &str| format!(r#"{{"key":{key},"raw":{raw},"name":"é"}}"#);
    let good = [
        format!("[[],[[],{a}],null]"),
        format!(
            r#"[[{},{},{}],[[1],{a}],{{"some":{a}}}]"#,
            pair(&a, "[]"),
            pair(&b, "[255]"),
            pair(&a, "[1,7,0,0,0,0,0,0,0]")
        ),
        format!(r#"[[],[[1],{a}],{{"some":{b}}}]"#),
    ];
    let bad = [
        // Bytes for a key and a key for Bytes, at each place.
        format!(
            "[[{},{}],[[],{a}],null]",
            pair(&a, "[]"),
            pair("[1,7,0,0,0,0,0,0,0]", "[]")
        ),
        format!("[[{}],[[],{a}],null]", pair(&a, &a)),
        format!("[[],[{a},{a}],null]"),
        format!("[[],[[],[]],null]"),
        format!(r#"[[],[[],{a}],{{"some":[1]}}]"#),
    ];
    let cases: Vec<_> = good
        .iter()
        .chain(&bad)
        .map(|input| ("", input.as_str()))
        .collect();
    let runs = packaged.compare(&packaged.program("beside", &source), &cases);
    assert_eq!(succeeded(&runs), good.len(), "{runs:?}");
}

/// Keys that a loop replaces, that two paths join and that outlive what they
/// were made of. The harness overwrites freed memory.
#[test]
fn derived_keys_outlive_their_parents() {
    let packaged = Packaged::new();
    let source = format!(
        "{USE}use std.seq (append)
step(state, label) : (Key, Seq Key) × String → (Key, Seq Key) ←
  child ← derive(state.0, f\"{{label}}/{{length(state.1)}}\")
  (child, append(state.1, [child]))
walk(root, n) : Key × Int → Key ← iterate(k ↦ derive(k, uniformInt(k, 0, 9)), n, root)
main(root, labels, n) : Key × Seq String × Int → (Key, Seq Key, Key, Int) ←
  kept ← fold(step, (root, []), labels)
  end ← walk(kept.0, n)
  chosen ← if uniformInt(end, 0, 2) = 0 then kept.0 else end
  (chosen, kept.1, root, sum(map(k ↦ uniformInt(k, 0, 1000), kept.1)))
"
    );
    let root = key("1", "[]");
    let inputs = [
        format!("[{root},[],0]"),
        format!(r#"[{root},["","b","λ"],1]"#),
        format!(r#"[{root},["","b","λ"],2]"#),
        format!(r#"[{root},["x"],200]"#),
    ];
    let cases: Vec<_> = inputs.iter().map(|input| ("", input.as_str())).collect();
    let runs = packaged.compare(&packaged.program("outlive", &source), &cases);
    assert_eq!(succeeded(&runs), inputs.len(), "{runs:?}");
}

const MAKE: &str = "use std.random (Key, derive, key, restoreKey, saveKey, split, uniformF64At, uniformInt, uniformIntAt)\n";

fn messages(runs: &[Output]) -> Vec<String> {
    let message = |run| packaged::diagnostic(run)["message"].take();
    let text = |run| message(run).as_str().unwrap().to_owned();
    runs.iter().map(text).collect()
}

/// A program makes its own keys. Of several faults, the first in `run` is the
/// one that it reports.
#[test]
fn programs_make_keys_and_draw_from_them() {
    let packaged = Packaged::new();
    let source = format!(
        "{MAKE}main(seed, label, at) : Int × String × Int → (Key, F64, F64, Int, String, Bool, Seq Key) ←
  root ← key(seed)
  child ← derive(derive(root, label), at)
  saved ← saveKey(child)
  (root, uniformF64At(root, at), uniformF64At(child, 0), uniformInt(child, -5, 5), saved, restoreKey(saved) = child, split(child, 2))
"
    );
    let max = i64::MAX;
    let good = [
        r#"[0,"",0]"#.to_owned(),
        format!(r#"[{max},"a\u0000\u001f\u007f\"\\/é🙂\u2028",{max}]"#),
        r#"[42,"batch",1]"#.to_owned(),
        format!(r#"[1,"{}",7]"#, "\\u0001".repeat(300)),
    ];
    let bad = [
        r#"[-1,"",0]"#.to_owned(),
        format!(r#"[{},"",-1]"#, i64::MIN),
        r#"[0,"",-1]"#.to_owned(),
    ];
    let cases: Vec<_> = (good.iter().chain(&bad))
        .map(|input| ("", input.as_str()))
        .collect();
    let runs = packaged.compare(&packaged.program("make", &source), &cases);
    assert_eq!(succeeded(&runs), good.len(), "{runs:?}");
    let seed = "random seed must be nonnegative";
    let index = "random index must be nonnegative";
    let failures = messages(&runs[good.len()..]);
    for (message, why) in failures.iter().zip([seed, seed, index]) {
        assert!(message.ends_with(why), "{message}");
    }
}

/// The children of a key, and the limit of their number, which comes before
/// any allocation.
#[test]
fn split_counts_and_their_limit_match() {
    let packaged = Packaged::new();
    let source = format!(
        "{MAKE}main(root, count) : Key × Int → (Int, Int, Seq Key, Seq Bool) ←
  children ← split(root, count)
  shown ← if count > 3 then [children[0], children[count - 1]] else children
  (length(children), sum(map(child ↦ uniformInt(child, 0, 1000), children)), shown, map(child ↦ child = derive(root, 2), shown))
"
    );
    let roots = [key("7", "[]"), key("7", r#"[{"text":"é"},{"int":-1}]"#)];
    let limit = 1_000_000;
    let mut inputs = Vec::new();
    for count in [0, 1, 3, 4, limit, limit + 1, -1, i64::MAX, i64::MIN] {
        let root = &roots[usize::from(count < limit)];
        inputs.push(format!("[{root},{count}]"));
    }
    let cases: Vec<_> = inputs.iter().map(|input| ("", input.as_str())).collect();
    let mut program = packaged.program("split", &source);
    program.stock = false;
    let runs = packaged.compare(&program, &cases);
    assert_eq!(succeeded(&runs), 5, "{runs:?}");
    for message in messages(&runs[5..]) {
        assert!(
            message.ends_with("split count must be in 0..=1000000"),
            "{message}"
        );
    }
}

/// `restoreKey` reads a text itself, so it refuses what the reader of an input
/// takes: a repeated field.
#[test]
fn restored_texts_are_the_same_keys() {
    let packaged = Packaged::new();
    let source = format!(
        "{MAKE}main(saved) : String → (Key, String, Int) ←
  restored ← restoreKey(saved)
  (restored, saveKey(restored), uniformIntAt(restored, 0, 1000000, 3))
"
    );
    let taken = [
        key("0", "[]"),
        key("18446744073709551615", r#"[{"int":-9223372036854775808}]"#),
        key("1", r#"[{"text":"\ud83d\ude42\u0000é"},{"text":""}]"#),
        // Colons that belong to no field.
        key("1", r#"[{"text":"a:\":\\"},{"text":":"}]"#),
        format!(" {} \n", key("1", "[]")),
        format!(r#"[{NAME},7,[{{"int":1}}]]"#),
        format!(r#"{{"path":[],"seed":7,"generator":{{{NAME}:null}}}}"#),
    ];
    let refused = [
        String::new(),
        "null".into(),
        "{}".into(),
        "\u{feff}[]".into(),
        format!("{}x", key("1", "[]")),
        key("1", "[]").replace("-10/1", "-10/2"),
        key("-1", "[]"),
        key("-0", "[]"),
        key("7.0", "[]"),
        key("18446744073709551616", "[]"),
        key("1", r#"[{"int":1,"text":"a"}]"#),
        key("1", r#"[{"text":"\ud83d"}]"#),
        key("1", "[1]"),
        format!(r#"{{"generator":{NAME},"seed":7,"path":[],"x":1}}"#),
        format!(r#"{{"generator":{NAME},"seed":7,"seed":7,"path":[]}}"#),
        key("1", r#"[{"int":2,"int":2}]"#),
        format!(r#"{{"generator":{{{NAME}:null,{NAME}:null}},"seed":7,"path":[]}}"#),
        "[".repeat(200),
    ];
    let inputs: Vec<_> = (taken.iter().chain(&refused))
        .map(|text| format!("[{}]", Value::from(text.as_str())))
        .collect();
    let cases: Vec<_> = inputs.iter().map(|input| ("", input.as_str())).collect();
    let mut program = packaged.program("restore", &source);
    program.stock = false;
    let runs = packaged.compare(&program, &cases);
    assert_eq!(succeeded(&runs), taken.len(), "{runs:?}");
    for message in messages(&runs[taken.len()..]) {
        let why = "invalid or unsupported versioned random key JSON";
        assert!(message.ends_with(why), "{message}");
    }
}

/// Made keys in loops, in functions that call themselves, on both sides of a
/// condition, and in collections that outlive what they were made of.
#[test]
fn made_keys_live_in_loops_and_collections() {
    let packaged = Packaged::new();
    let source = format!(
        "{MAKE}use std.collections as collections
use std.seq (append, range)
type Held ← Kept(Key) | Saved(String) | Many(Seq Key)
hold(k, n) : Key × Int → Held ←
  if n = 0 then Kept(k) else if n = 1 then Saved(saveKey(k)) else Many(split(k, n))
walk(root: Key, ns: Seq Int) → Seq Key ← match ns
  [] → [root]
  [n, ..rest] → append(walk(split(root, n + 1)[n], rest), [root])
main(seed, n) : Int × Int → (Seq Held, Seq Key, Map String Key, Seq (Seq Key), Option Key) ←
  roots ← map(key, range(0, n))
  path ← walk(key(seed), range(0, n))
  folded ← fold((k, i) ↦ if uniformInt(k, 0, 2) = 0 then key(i) else split(k, i + 1)[i], key(seed), range(0, n))
  named ← collections.mapFromEntries(map(k ↦ (saveKey(k), k), append(roots, append(split(folded, n), [key(0), key(0)]))))
  chosen ← if n > 2 then Some(restoreKey(saveKey(folded))) else None()
  (map(k ↦ hold(k, uniformInt(k, 0, 4)), roots), path, named, map(k ↦ split(k, 2), path), chosen)
"
    );
    let inputs = ["[7,0]", "[7,1]", "[0,3]", "[123456789,30]", "[-1,2]"];
    let cases: Vec<_> = inputs.iter().map(|&input| ("", input)).collect();
    let mut program = packaged.program("collect", &source);
    // Stock Rust has no functions that call themselves.
    program.stock = false;
    let runs = packaged.compare(&program, &cases);
    assert_eq!(succeeded(&runs), inputs.len() - 1, "{runs:?}");
}

#[test]
fn tasks_make_and_draw_keys() {
    let packaged = Packaged::new();
    let source = format!(
        "{MAKE}use std.task as task
draw(root, n, unit) : Key × Int × Unit → (Seq Int, Key) ←
  children ← split(root, n)
  (map(child ↦ uniformInt(child, 0, 1000), children), derive(root, \"done\"))
work(seed, n, unit) ←
  root ← key(seed)
  a ← task.spawn(draw(derive(root, \"a\"), n), [])
  b ← task.spawn(draw(derive(root, \"b\"), n + 1), [])
  _ ← task.yield()
  (task.join(b), task.join(a), root)
main(seed, n) : Int × Int → (Option (Seq Int, Key), Option (Seq Int, Key), Key) ← task.scope(work(seed, n))
"
    );
    let inputs = ["[7,0]", "[7,20]", "[7,-1]", "[7,1000000]", "[-7,2]"];
    let cases: Vec<_> = inputs.iter().map(|&input| ("", input)).collect();
    let mut program = packaged.program("tasks", &source);
    program.stock = false;
    let runs = packaged.compare(&program, &cases);
    assert_eq!(succeeded(&runs), 2, "{runs:?}");
}
