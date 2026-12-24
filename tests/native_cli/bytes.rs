//! Operations between String and Bytes, compared with the interpreter over
//! empty, multibyte, invalid, boundary and large inputs. Most results borrow
//! their source, so each operation also runs where that source ends first.
use super::{TESSERA, call, flat, fs, quoted, success};
use std::{path::Path, process::Command};

const HEADER: &str = "use std.bytes as bytes\nuse std.seq as seq\n\n";

/// One operation, its result type, and its value from `s`, `b` and `n`.
const OPERATIONS: &[(&str, &str, &str)] = &[
    ("encode", "Bytes", "encodeUtf8(s)"),
    ("slice-bytes", "Bytes", "slice(n, length(b) - 1, b)"),
    (
        "slice-encoded",
        "Bytes",
        "slice(n, length(b), encodeUtf8(f\"{s}{s}\"))",
    ),
    ("slice-text", "String", "slice(n, length(s) - 1, s)"),
    ("decode", "Result String Utf8Error", "decodeUtf8(b)"),
    (
        "decode-slice",
        "Result String Utf8Error",
        "decodeUtf8(slice(n, length(b), b))",
    ),
    ("fallback", "String", "utf8Or(s, decodeUtf8(b))"),
    (
        "error-offset",
        "Int",
        "utf8ErrorOffset(decodeUtf8(slice(1, length(b), b)))",
    ),
    ("rune", "Rune", "s[n]"),
    ("byte", "Int", "toInt(b[n])"),
    (
        "sizes",
        "Int",
        "length(b) × 100 + length(encodeUtf8(s)) × 10 + length(s)",
    ),
    (
        "round-trip",
        "Bytes",
        "encodeUtf8(utf8Or(\"\", decodeUtf8(b)))",
    ),
    (
        "chunk",
        "Result (String, Int) bytes.Error",
        "fed(bytes.utf8Decoder(6), slice(0, n, b), slice(n, length(b), b))",
    ),
];

/// Every place a value can go. `local` ends the owner that its result may
/// borrow; the loops replace, keep and reject the state that holds one.
const FLOW: &str = "type Keep ← One({t}) | Two(String, {t}) | Zero

make(s, b, n) ← {make}

local(s, n) ←
  owned ← f\"{s}é{n}\"
  make(owned, encodeUtf8(owned), n)

turn(keep, i, s) ← match keep
  One(x) if i = 1 → Two(f\"{s}{i}\", x)
  One(x) → One(local(s, i))
  Two(t, x) → if i = 0 then Zero() else One(x)
  Zero → One(local(\"zé\", i))

check(x, i, s) : {t} × Int × String → Result ({t}) String ←
  if i = 4 then Err(f\"four {s}\") else if i = 2 then Ok(x) else Ok(local(s, i))

fed(decoder, a, b) ←
  start ← decoder?
  one ← bytes.utf8Feed(start, a)?
  two ← bytes.utf8Feed(one.next, b)?
  _ ← bytes.utf8Finish(two.next)?
  Ok((f\"{one.text}|{two.text}\", length(two.text)))

main(s, b, n) : String × Bytes × Int → Result ({t}, {t}, Option ({t}), Keep, Bool) String ←
  first ← make(s, b, n)
  inner ← local(s, n)
  picked ← if n = 0 then Some(first) else if n = 1 then Some(inner) else None()
  kept ← fold((keep, i) ↦ turn(keep, i, s), One(first), [n, 1, 0, 0])
  last ← tryFold((x, i) ↦ check(x, i, s), inner, [2, n, 1])?
  Ok((first, last, picked, kept, first = inner))
";

/// Programs whose failures or storage the template does not reach.
const PROGRAMS: &[(&str, &str, &[&str])] = &[
    // Only the declared result has room for bytes; no value holds any.
    (
        "absent",
        "main(n) : Int → Option Bytes ← None",
        &["1"],
    ),
    (
        "absent-ok",
        "main(s) : String → (Int, Result Bytes String) ← (1, Err(s))",
        &["[\"é\"]", "[\"\"]"],
    ),
    (
        "absent-nested",
        "main(n) : Int → (Option (Bytes, Int), Result (Option Bytes) Int) ← (None, Err(quotient(6, n)))",
        &["2", "0"],
    ),
    // Constants that are no text, are empty, leave a branch, are stored,
    // outlive an owner and are dropped by a failure.
    (
        "literals",
        "type Kept ← ⟨last: Bytes ∥ all: Seq Bytes⟩

main(s, n) : String × Int → Result (Bytes, Bytes, Kept, Seq Int, Bool) String ←
  chosen ← picked(n, s)
  kept ← fold(keep, start(), [n, 1, 2, n])
  sizes ← map(b ↦ length(b), kept.all)
  if n = 3 then Err(decoded(high())) else Ok((chosen, nothing(), kept, seq.append([quotient(6, n)], sizes), chosen = high()))

high() → Bytes ← [0, 195, 255]

nothing() → Bytes ← []

picked(n: Int, s: String) → Bytes ← if n = 1 then high() else if n = 2 then nothing() else encodeUtf8(f\"{s}!\")

start() → Kept ← ⟨last: [10] ∥ all: [[], [7, 0]]⟩

keep(kept: Kept, i: Int) → Kept ←
  ⟨last: if i = 2 then high() else kept.last ∥ all: seq.append(kept.all, [kept.last, picked(i, \"x\")])⟩

decoded(b: Bytes) → String ← utf8Or(\"not text\", decodeUtf8(b))
",
        &["[\"é\",1]", "[\"\",2]", "[\"a\",3]", "[\"a\",0]", "[\"a\",4]"],
    ),
    // Equal contents and capacities, however they were appended.
    (
        "builder-equality",
        "main(room, a, b) : (Int, Int) × Seq String × Seq String → Result (Bool, Bool, Bool, Bool) bytes.Error ←
  left ← tryFold(add, bytes.builder(room.0)?, a)?
  right ← tryFold(add, bytes.builder(room.1)?, b)?
  next ← add(left, \"!\")?
  Ok((left = right, Some(left) = Some(right), left ≠ next, bytes.finish(left) = bytes.finish(right)))

add(kept, part) : bytes.Builder × String → Result bytes.Builder bytes.Error ← bytes.append(kept, encodeUtf8(part))
",
        &[
            "[[9,9],[],[]]",
            "[[9,8],[],[]]",
            "[[9,9],[\"ab\",\"c\"],[\"a\",\"bc\"]]",
            "[[9,8],[\"ab\",\"c\"],[\"a\",\"bc\"]]",
            "[[9,9],[\"\",\"abc\"],[\"a\",\"\",\"b\",\"c\"]]",
            "[[9,9],[\"ab\",\"c\"],[\"a\",\"bd\"]]",
            "[[9,9],[\"ab\"],[\"a\",\"b\",\"c\"]]",
            "[[9,9],[\"\"],[]]",
        ],
    ),
    // The old builder is read again, so an append must not change it.
    (
        "builder",
        "type Kept ← ⟨last: bytes.Builder ∥ all: Seq Int⟩

main(room, parts) : Int × Seq String → Result (Bytes, Bytes, Bytes, Seq Int) bytes.Error ←
  empty ← bytes.builder(room)?
  first ← bytes.append(empty, encodeUtf8(\"é\"))?
  left ← bytes.append(first, encodeUtf8(\"left\"))?
  right ← bytes.append(first, bytes.finish(left))?
  done ← tryFold(add, start(right), parts)?
  Ok((bytes.finish(first), bytes.finish(left), bytes.finish(done.last), done.all))

start(last) : bytes.Builder → Kept ← ⟨last: last ∥ all: []⟩

add(kept, part) : Kept × String → Result Kept bytes.Error ←
  next ← bytes.append(kept.last, encodeUtf8(part))?
  Ok(⟨last: next ∥ all: seq.append(kept.all, [length(bytes.finish(next))])⟩)
",
        &[
            "[100,[]]",
            "[100,[\"a\",\"\",\"日本\",\"0123456789012345678901234567890123456789\"]]",
            "[8,[]]",
            "[1,[]]",
            "[9,[\"a\",\"b\"]]",
            "[-1,[]]",
        ],
    ),
    // The start is checked, then the end, then the range.
    (
        "text-bounds",
        "main(s, i, j) : String × Int × Int → String ← slice(i, j, s)",
        &[
            "[\"héllo\",0,5]",
            "[\"héllo\",1,2]",
            "[\"héllo\",5,5]",
            "[\"\",0,0]",
            "[\"\",0,1]",
            "[\"héllo\",-1,-2]",
            "[\"héllo\",0,-9223372036854775808]",
            "[\"héllo\",3,2]",
            "[\"héllo\",5,6]",
            "[\"héllo\",6,6]",
            "[\"é\",0,9223372036854775807]",
            "[\"é\",9223372036854775807,0]",
        ],
    ),
    (
        "byte-bounds",
        "main(b, i, j) : Bytes × Int × Int → Bytes ← slice(i, j, b)",
        &[
            "[[195,169,0],0,3]",
            "[[195,169,0],1,2]",
            "[[195,169,0],3,3]",
            "[[],0,0]",
            "[[],0,1]",
            "[[195],-1,-2]",
            "[[195],0,-1]",
            "[[195,169],2,1]",
            "[[195,169],2,3]",
            "[[1],0,9223372036854775807]",
            "[[1],-9223372036854775808,1]",
        ],
    ),
    (
        "rune-bounds",
        "main(s, i) : String × Int → Rune ← s[i]",
        &[
            "[\"a🙂é\",0]",
            "[\"a🙂é\",2]",
            "[\"a🙂é\",3]",
            "[\"a🙂é\",-1]",
            "[\"\",0]",
            "[\"a\",9223372036854775807]",
            "[\"a\",-9223372036854775808]",
        ],
    ),
    (
        "arguments",
        "main(b, o, r) : Bytes × Option Bytes × Result String Utf8Error → ⟨b: Bytes ∥ o: Option Bytes ∥ r: Result String Utf8Error ∥ same: Bool⟩ ←
  ⟨b: b ∥ o: o ∥ r: r ∥ same: o = Some(b)⟩",
        &[
            "[[0,255],{\"some\":[0,255]},{\"ok\":\"é\"}]",
            "[[],null,{\"ok\":\"\"}]",
            "[[1],{\"some\":[]},{\"err\":1}]",
            "[[256],null,{\"ok\":\"\"}]",
            "[[-1],null,{\"ok\":\"\"}]",
            "[[1.0],null,{\"ok\":\"\"}]",
            "[\"a\",null,{\"ok\":\"\"}]",
            "[[1],{\"some\":[\"x\"]},{\"ok\":\"\"}]",
            "[null,null,null]",
            "[[1]]",
            "7",
        ],
    ),
    // An Err of the entry is a failure of the run.
    (
        "returned",
        "main(b) : Bytes → Result Int Utf8Error ←
  text ← decodeUtf8(b)?
  Ok(length(text))",
        &["[[195,169]]", "[[65,195]]", "[[255]]", "[[]]"],
    ),
    // Fixed-width reads index and slice a view of the argument.
    (
        "integers",
        "main(b) : Bytes → Result (Int, Int, Bytes) bytes.Error ←
  start ← bytes.cursor(bytes.view(b))
  a ← bytes.readI16BE(start)?
  d ← bytes.readI64LE(a.next)?
  rest ← bytes.subview(bytes.view(b), 1, 4)?
  Ok((a.value, d.value, bytes.copy(rest)))",
        &[
            "[[255,254,1,2,3,4,5,6,7,8]]",
            "[[128,0,0,0,0,0,0,0,0,128]]",
            "[[1,2,3]]",
            "[[]]",
        ],
    ),
];

/// Whole, unfinished, stray, overlong, surrogate and out-of-range sequences.
const BYTES: [&[u8]; 9] = [
    b"",
    b"ab",
    "é🙂".as_bytes(),
    b"\xf0\x9f\x99",
    b"a\x80b",
    b"\xc0\x80",
    b"\xed\xa0\x80",
    b"\xf4\x90\x80\x80",
    b"\0\xff",
];

/// Each operation in every position, for one part of the operations.
pub fn verify(
    root: &Path,
    backend: &str,
    tools: &Path,
    build: &flat::Build<'_>,
    part: impl Fn(usize) -> bool,
) {
    let texts = ["", "a", "é🙂", "日本語"];
    let mut programs = Vec::new();
    for (at, &(name, ty, make)) in OPERATIONS.iter().enumerate() {
        if !part(at) {
            continue;
        }
        let source = HEADER.to_owned() + &FLOW.replace("{t}", ty).replace("{make}", make);
        let mut inputs = Vec::new();
        for (i, bytes) in BYTES.iter().enumerate() {
            for n in 0..3 {
                let text = quoted(texts[(i + n) % texts.len()]);
                inputs.push(format!("[{text},{bytes:?},{n}]"));
            }
        }
        inputs.extend([-1, 4].map(|n| format!("[\"日本語日本\",[65,66,195,169,67],{n}]")));
        programs.push((format!("bytes-{name}"), source, inputs));
    }
    let cases: Vec<_> = programs
        .iter()
        .map(|(name, source, inputs)| ((name.as_str(), source.as_str(), &inputs[..]), false))
        .collect();
    flat::compare(root, backend, tools, build, &cases);
}

pub fn verify_programs(root: &Path, backend: &str, tools: &Path, build: &flat::Build<'_>) {
    let named: Vec<_> = PROGRAMS
        .iter()
        .map(|(name, body, inputs)| {
            (
                format!("bytes-{name}"),
                format!("{HEADER}{body}\n"),
                *inputs,
            )
        })
        .collect();
    let cases: Vec<_> = named
        .iter()
        .map(|(name, source, inputs)| ((name.as_str(), source.as_str(), *inputs), false))
        .collect();
    flat::compare(root, backend, tools, build, &cases);

    // A chunk ends anywhere: every input in chunks of every size, with the
    // unfinished character and the text so far as loop state.
    let chunks = "main(b, size, starts) : Bytes × Int × Seq Int → Result (String, Int) bytes.Error ←
  first ← bytes.utf8Decoder(20)?
  done ← tryFold((state, at) ↦ step(b, size, state, at), ⟨text: \"\" ∥ next: first ∥ count: 0⟩, starts)?
  _ ← bytes.utf8Finish(done.next)?
  Ok((done.text, done.count))

step(b, size, state, at) ←
  end ← if at + size < length(b) then at + size else length(b)
  part ← bytes.utf8Feed(state.next, slice(at, end, b))?
  Ok(⟨text: f\"{state.text}{part.text}\" ∥ next: part.next ∥ count: state.count + 1⟩)
";
    let mut inputs = Vec::new();
    let long = "a日é🙂".repeat(3).into_bytes();
    let mixed = [b"x\xe6\x97\xa5".as_slice(), b"\xf0\x9f\x99"].concat();
    for bytes in BYTES.into_iter().chain([&mixed[..], &long[..20], &long]) {
        for size in 1..5 {
            let starts: Vec<_> = (0..bytes.len()).step_by(size).collect();
            inputs.push(format!("[{bytes:?},{size},{starts:?}]"));
        }
    }
    let source = format!("{HEADER}{chunks}");
    // Megabytes, sliced and decoded at a character boundary and beside one.
    let huge = "main(s, i) : String × Int → Result (Int, Rune, Int, Bool) Utf8Error ←
  raw ← encodeUtf8(s)
  text ← decodeUtf8(slice(0, i × 3, raw))?
  Ok((length(raw), text[i - 1], length(slice(1, i, text)), encodeUtf8(text) = raw))
";
    let text = quoted(&"日".repeat(400_000));
    let sizes = [400_000, 399_999, 400_001, 0].map(|i| format!("[{text},{i}]"));
    let cases = [
        (("bytes-chunks", source.as_str(), &inputs[..]), false),
        (("bytes-huge", huge, &sizes[..]), false),
    ];
    flat::compare(root, backend, tools, build, &cases);

    // Owners made in an iteration end with it, also when it fails: 3000
    // rounds over 64 KiB fit in a 64 MiB address space.
    let source = root.join("bytes-bounded.tes");
    let binary = root.join(format!("{backend}-bytes-bounded"));
    fs::write(&source, format!("{HEADER}{BOUNDED}")).unwrap();
    success(&build(backend, &source, &binary, tools).output().unwrap());
    let output = call(
        Command::new("/bin/sh")
            .args(["-c", "ulimit -v 65536 && exec \"$0\""])
            .arg(&binary),
        tools,
        &format!("[{},3000]", quoted(&"é".repeat(1 << 15))),
    );
    success(&output);
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        format!("⟨result: {}⟩\n", 3000 * (1 << 15))
    );
    older_package(root, backend, tools, "flat-bytes", BEFORE);
}

/// Each round decodes a new text in two chunks, and fails to decode a part.
const BOUNDED: &str =
    "main(s, n) : String × Int → Int ← iterate(total ↦ total + round(s, total), n, 0)

round(s, total) : String × Int → Int ←
  made ← if total < 0 then s else f\"{s}é\"
  raw ← encodeUtf8(made)
  bad ← match decodeUtf8(slice(1, length(raw), raw))
    Ok(_) → 1
    Err(_) → 0
  match halves(raw)
    Ok(size) → size + bad - 1
    Err(_) → 0

halves(raw) : Bytes → Result Int bytes.Error ←
  start ← bytes.utf8Decoder(100000)?
  one ← bytes.utf8Feed(start, slice(0, 1001, raw))?
  two ← bytes.utf8Feed(one.next, slice(1001, length(raw), raw))?
  Ok(length(one.text) + length(two.text))
";

const MISSING: &str = "does not advertise operations between String and Bytes";
const EFFECTS: &str = "native-effects";
/// A name, a program, the flag of its build and why it is refused.
const BEFORE: &[(&str, &str, &str, &str)] = &[
    (
        "inside",
        "main(s) : String → Int ← length(encodeUtf8(s))\n",
        "",
        MISSING,
    ),
    (
        "argument",
        "main(b) : Bytes → Int ← length(b)\n",
        "",
        MISSING,
    ),
    (
        "error",
        "main(r) : Result Int Utf8Error → Bool ← isOk(r)\n",
        "",
        MISSING,
    ),
    (
        "with-effects",
        "use std.io (printOrFail)\nmain(s) : String → Rune ←\n  _ ← printOrFail(s)\n  s[0]\n",
        EFFECTS,
        MISSING,
    ),
    // Values without Bytes, and Bytes that only effects read, were served
    // before.
    (
        "plain",
        "main(s, o) : String × Option Int → Result (String, Int) String ← match o\n  Some(n) → Ok((f\"{s}{n}\", length(s)))\n  None → Err(s)\n",
        "",
        "",
    ),
    (
        "effect-bytes",
        "use std.fs as fs\nmain(n) : Int → Result Bytes IOError ← fs.tryReadBytes(\"a\", n)\n",
        EFFECTS,
        "",
    ),
];

/// A package without `feature` refuses the programs that need it before a
/// link, with the given message, and still serves the others.
pub fn older_package(
    root: &Path,
    backend: &str,
    tools: &Path,
    feature: &str,
    programs: &[(&str, &str, &str, &str)],
) {
    let runtime = root.join("runtime");
    let older = root.join(format!("{backend}-before-{feature}"));
    let request = root.join(format!("{backend}-without-{feature}.json"));
    let without = |path: &Path| {
        let mut value: serde_json::Value =
            serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        let features = value["identity"]["features"].as_array_mut().unwrap();
        let count = features.len();
        features.retain(|known| known != feature);
        assert_eq!(features.len() + 1, count, "{path:?}");
        value
    };
    fs::write(
        &request,
        without(&root.join("requirement.json")).to_string(),
    )
    .unwrap();
    let manifest = without(&runtime.join("runtime-manifest.json"));
    fs::create_dir(&older).unwrap();
    let helpers = manifest["tools"].as_object();
    let components = manifest["components"].as_object().unwrap().iter();
    for (_, component) in components.chain(helpers.into_iter().flatten()) {
        let file = component["file"].as_str().unwrap();
        fs::hard_link(runtime.join(file), older.join(file)).unwrap();
    }
    fs::write(older.join("runtime-manifest.json"), manifest.to_string()).unwrap();

    for &(name, body, effects, message) in programs {
        let source = root.join(format!("{backend}-{feature}-{name}.tes"));
        let output = root.join(format!("{backend}-{feature}-{name}"));
        fs::write(&source, body).unwrap();
        let mut command = Command::new(TESSERA);
        command
            .arg("build")
            .arg(&source)
            .args(["--backend", backend, "--runtime-dir"])
            .arg(&older)
            .arg("--runtime-requirement")
            .arg(&request)
            .arg("-o")
            .arg(&output)
            .env("PATH", tools);
        if !effects.is_empty() {
            command.arg(format!("--{effects}"));
        }
        let result = command.output().unwrap();
        let stderr = String::from_utf8_lossy(&result.stderr);
        assert_eq!(result.status.success(), message.is_empty(), "{stderr}");
        assert_eq!(output.exists(), message.is_empty(), "{name}");
        assert!(stderr.contains(message), "{name}: {stderr}");
    }
}
