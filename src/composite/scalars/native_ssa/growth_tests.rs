//! Repeated updates copy a bounded number of bytes for each item, and a value
//! that is read again after its update is copied. The runtime helpers count
//! copied bytes; allocated bytes also show a copy made by generated code.
use crate::{
    modules::Project,
    native_ssa::{self, FAILURE_WORDS, FunctionId, clif, storage::StorageVerified},
};
use std::{fmt::Write, fs, path::Path, process::Command};

const HEAD: &str = "use std.bytes\nuse std.csv\nuse std.json\nuse std.text\nuse std.collections as c\nuse std.seq\nnone() → Seq Int ← []\none(x: Int) → Seq Int ← [x]\n";

#[derive(Debug)]
struct Traffic {
    result: i64,
    copied: usize,
    allocated: usize,
    nanos: u128,
}

/// Run an `Int → Int` entry on the Cranelift object for each size.
fn traffic(body: &str, sizes: &[i64]) -> Vec<Traffic> {
    let main = r#"
fn main() {
    for n in std::env::args().skip(1) {
        let n: i64 = n.parse().unwrap();
        let before = (blocks::traffic(), texts::copied() + bytes::traffic());
        let (mut out, mut failure) = ([0u64; 1], [0u64; 18]);
        let start = std::time::Instant::now();
        let status = invoke(n, &mut out, &mut failure);
        let nanos = start.elapsed().as_nanos();
        assert_eq!(status, 0, "{failure:?}");
        let (after, text) = (blocks::traffic(), texts::copied() + bytes::traffic() - before.1);
        println!("{} {} {} {nanos}", out[0] as i64, after.0 - before.0.0 + text, after.1 - before.0.1 + text);
        let (made, freed, live) = blocks::counts();
        assert_eq!((made, live, texts::bytes().0), (freed, 0, 0));
        assert_eq!(texts::counts().0, texts::counts().1);
    }
}"#;
    fixture(body, main, sizes, |_| ())
        .0
        .lines()
        .map(|line| {
            let mut words = line.split(' ');
            let mut next = || words.next().unwrap();
            Traffic {
                result: next().parse().unwrap(),
                copied: next().parse().unwrap(),
                allocated: next().parse().unwrap(),
                nanos: next().parse().unwrap(),
            }
        })
        .collect()
}

/// The output of a program whose `main` calls an `Int → Int` entry with
/// `invoke`, and what `inspect` reads from the module.
fn fixture<T>(
    body: &str,
    main: &str,
    sizes: &[i64],
    inspect: impl Fn(native_ssa::Verified<'_>) -> T,
) -> (String, T) {
    fixture_with("", &format!("{HEAD}{body}"), main, sizes, inspect)
}

/// The same for a whole program and with more modules of the runtime.
pub(super) fn fixture_with<T>(
    modules: &str,
    body: &str,
    main: &str,
    sizes: &[i64],
    inspect: impl Fn(native_ssa::Verified<'_>) -> T,
) -> (String, T) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let entry = root.join("entry.tes");
    fs::write(&entry, body).unwrap();
    let linked = Project::load(&entry).unwrap().link().unwrap();
    let consume = |checked: StorageVerified<'_>, entry: FunctionId| {
        let module = checked.ssa();
        let mut admitted = native_ssa::sequence::admitted(module);
        admitted.extend(native_ssa::text::admitted(module));
        admitted.extend(native_ssa::rows::admitted(module));
        admitted.extend(native_ssa::bytes::admitted(module));
        fs::write(
            root.join("kernel.o"),
            clif::emit(module, &admitted).unwrap(),
        )
        .unwrap();
        (entry, inspect(module))
    };
    let (entry, found) = linked
        .with_wide_native_values(consume)
        .unwrap_or_else(|failure| panic!("{body}\n{failure:?}"));
    // The shared JSON sources name their reference count so.
    let mut fixture =
        String::from("#![allow(dead_code)]\nmod shared { pub(crate) use std::rc::Rc as Arc; }\n");
    for name in [
        "sequence_i64_v1",
        "utf8_v1",
        "rows_v1",
        "bytes_v1",
        "tokens_v1",
    ] {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("runtime/native_cpu")
            .join(format!("{name}.rs"));
        writeln!(fixture, "#[path={path:?}] mod {name};").unwrap();
    }
    fixture.push_str(modules);
    writeln!(
        fixture,
        r#"unsafe extern "C" {{ fn tessera_fn_{0}(a: *const u64, r: *mut u64, f: *mut u64) -> u32; }}
use sequence_i64_v1::accounting as blocks;
use utf8_v1::accounting as texts;
use bytes_v1::accounting as bytes;
fn invoke(n: i64, out: &mut [u64; 1], failure: &mut [u64; {FAILURE_WORDS}]) -> u32 {{
    unsafe {{ tessera_fn_{0}([n as u64].as_ptr(), out.as_mut_ptr(), failure.as_mut_ptr()) }}
}}
{main}"#,
        entry.0
    )
    .unwrap();
    fs::write(root.join("fixture.rs"), fixture).unwrap();
    let run = |command: &mut Command| {
        let output = command.output().unwrap();
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{body}\n{error}");
        String::from_utf8(output.stdout).unwrap()
    };
    run(Command::new("rustc").current_dir(root).args([
        "--edition=2024",
        "-Copt-level=2",
        "--cfg",
        "test",
        "-Cpanic=abort",
        "-Clink-arg=kernel.o",
        "fixture.rs",
    ]));
    let printed = run(Command::new(root.join("fixture")).args(sizes.iter().map(i64::to_string)));
    (printed, found)
}

const TEN_K: i64 = 10_000;

/// Copied bytes for each item stay below `bytes` from 10k to 1M items, and
/// time does not grow with the square of the size.
fn linear(body: &str, bytes: usize, result: impl Fn(i64) -> i64) {
    let sizes = [TEN_K, 10 * TEN_K, 100 * TEN_K];
    let runs = traffic(body, &sizes);
    for (&n, run) in sizes.iter().zip(&runs) {
        assert_eq!(run.result, result(n), "{body}");
        assert!(run.copied <= bytes * n as usize, "{n}: {run:?}\n{body}");
        assert!(
            run.allocated <= 4 * bytes * n as usize,
            "{n}: {run:?}\n{body}"
        );
    }
    // 100 times the items; a quadratic loop would take 10,000 times as long.
    let [small, .., large] = runs.as_slice() else {
        unreachable!()
    };
    assert!(
        large.nanos < 1_500 * small.nanos.max(20_000),
        "{runs:?}\n{body}"
    );
}

/// The old value is read after its update, so each update copies it.
fn copies(body: &str, bytes: usize, result: impl Fn(i64) -> i64) {
    let sizes = [500, 1000];
    for (n, run) in sizes.into_iter().zip(traffic(body, &sizes)) {
        assert_eq!(run.result, result(n), "{body}");
        let square = (n * n) as usize;
        assert!(run.allocated >= bytes * square / 2, "{n}: {run:?}\n{body}");
    }
}

/// A list that is only counted is not made, so it allocates nothing (bn-10a7h).
#[test]
fn counting_a_table_makes_no_list() {
    let sizes = [100, 3200];
    let program = |count: &str| {
        format!(
            "main(n) : Int → Int ←
  s ← c.setFromItems(seq.range(0, n))
  m ← c.mapFromEntries(map(k ↦ ((k, k), f\"{{k}}\"), seq.range(0, n)))
  fold((t, k) ↦ t + k + {count}, 0, seq.range(0, 100))
"
        )
    };
    let [short, items, keys] = [
        "length(s) + length(m)",
        "length(c.setItems(s)) + length(c.mapEntries(m))",
        "length(map(k ↦ k, c.setItems(s))) + length(c.keysOf(m))",
    ]
    .map(|count| traffic(&program(count), &sizes));
    for long in [items, keys] {
        for ((n, short), long) in sizes.iter().zip(&short).zip(&long) {
            assert_eq!(long.result, 4950 + 200 * n);
            assert_eq!(
                (long.result, long.copied, long.allocated),
                (short.result, short.copied, short.allocated),
                "{n}"
            );
        }
    }
}

#[test]
fn appending_items_and_blocks_is_linear() {
    linear(
        "main(n: Int) → Int ← length(iterate(s ↦ seq.append(s, one(length(s))), n, none()))\n",
        40,
        |n| n,
    );
    linear(
        "block(i: Int) → Seq Int ← [i, 1, 2, 3, 4, 5, 6, 7]
main(n: Int) → Int ←
  s ← iterate(s ↦ seq.append(s, block(length(s))), n, none())
  length(s) + s[length(s) - 8]
",
        8 * 40,
        |n| 8 * n + 8 * (n - 1),
    );
    linear(
        "empty() → Seq String ← []
word(x: Int) → Seq String ← [f\"w{x}\"]
main(n: Int) → Int ←
  s ← iterate(s ↦ seq.append(s, word(1)), n, empty())
  length(s) + length(s[length(s) - 1])
",
        120,
        |n| n + 2,
    );
}

#[test]
fn table_updates_are_linear() {
    linear(
        "main(n: Int) → Int ←
  m ← iterate(m ↦ c.mapInsert(length(m), 1, m), n, c.mapFromEntries([(0, 0)]))
  length(m) + c.mapGet(n, m)
",
        80,
        |n| n + 2,
    );
    // Replaced text becomes waste, which compaction bounds.
    linear(
        "main(n: Int) → Int ←
  m ← iterate(m ↦ c.mapInsert(0, \"abcdefgh\", m), n, c.mapFromEntries([(0, \"\")]))
  length(c.mapGet(0, m))
",
        80,
        |_| 8,
    );
}

/// A constructor allocates one block for its own fields, however large the
/// values below it are, and a value that is used twice is not copied.
#[test]
fn recursive_values_share_what_they_hold() {
    let head = "pub type T ← Leaf | Node(T, Int, T)
value(t: T) → Int ←
  match t
    Leaf() → 0
    Node(_, v, _) → v
";
    for step in [
        "Node(t, i, Leaf())",
        // 2^n paths lead to the first value.
        "Node(t, i, t)",
        // The root changes, and its children stay.
        "root(t, i)",
    ] {
        let body = format!(
            "{head}root(t: T, i: Int) → T ←
  match t
    Leaf() → Node(Node(Leaf(), 7, Leaf()), i, Leaf())
    Node(l, _, r) if value(l) = 7 → Node(l, i, Node(r, i, l))
    Node(l, _, r) → Node(r, i, l)
main(n: Int) → Int ← value(fold((t, i) ↦ {step}, Leaf(), seq.range(0, n)))
"
        );
        linear(&body, 200, |n| n - 1);
    }
}

const BELOW: &str = "pub type J ← Null | Num(Int) | Arr(Seq J) | Obj(Map Int J)
size(v: J) → Int ←
  match v
    Arr(xs) → length(xs)
    Obj(m) → length(m)
    _ → 0
push(v: J, i: Int) → J ←
  match v
    Arr(xs) → Arr(seq.append(xs, [Num(i)]))
    _ → Arr([v])
";

/// The same for types that contain themselves only below a collection: a new
/// level costs one block, however large the values in it are.
#[test]
fn values_recursive_below_a_collection_share_what_they_hold() {
    for (step, size) in [
        ("Arr([t, Num(i)])", 2),
        // 2^n paths lead to the first value.
        ("Arr([t, t, t])", 3),
        ("Obj(c.mapFromEntries([(1, t), (2, Arr([t]))]))", 2),
    ] {
        linear(
            &format!(
                "{BELOW}main(n: Int) → Int ← size(fold((t, i) ↦ {step}, Null(), seq.range(0, n)))\n"
            ),
            700,
            |_| size,
        );
    }
    // Joined rows share them too, those of the key as well.
    for key in ["i", "Arr([Num(i)])"] {
        linear(
            &format!(
                "use std.table (leftJoin)
pub type J ← Null | Num(Int) | Arr(Seq J)
main(n: Int) → Int ←
  rows ← map(i ↦ ({key}, Arr([Num(i), Null()])), seq.range(0, n))
  length(leftJoin(rows, rows))
"
            ),
            700,
            |n| n,
        );
    }
}

/// A list in such a value grows in place, at the top and where a map holds it.
/// If another value still has it, the first append copies its rows once.
#[test]
fn lists_in_recursive_values_grow_in_place() {
    linear(
        &format!(
            "{BELOW}main(n: Int) → Int ← size(fold((v, i) ↦ push(v, i), Arr([Null()]), seq.range(0, n)))\n"
        ),
        300,
        |n| n + 1,
    );
    linear(
        &format!(
            "{BELOW}main(n: Int) → Int ← size(c.mapGet(7, fold((m, i) ↦ c.mapInsert(7, push(c.mapGet(7, m), i), m), c.mapFromEntries([(7, Arr([Null()]))]), seq.range(0, n))))\n"
        ),
        300,
        |n| n + 1,
    );
    // `old` holds the list too, and is read at the end.
    linear(
        &format!(
            "{BELOW}main(n: Int) → Int ←
  old ← c.mapFromEntries([(7, Arr(map(i ↦ Num(i), seq.range(0, n))))])
  new ← fold((m, i) ↦ c.mapInsert(7, push(c.mapGet(7, m), i), m), old, seq.range(0, n))
  1000 × size(c.mapGet(7, new)) + size(c.mapGet(7, old))
"
        ),
        500,
        |n| 2000 * n + n,
    );
}

#[test]
fn unchanged_state_fields_are_not_copied() {
    // Fields `a`, `b` and `c` hold 1,000 items and never change.
    linear(
        "type State ← ⟨a: Seq Int ∥ b: Seq String ∥ c: String ∥ d: Seq Int ∥ n: Int⟩
step(s: State, i: Int) → Result State String ←
  if s.n < 0 then Err(\"stop\") else Ok(⟨s ∥ d: seq.append(s.d, one(i)) ∥ n: s.n + 1⟩)
main(n: Int) → Int ←
  xs ← iterate(s ↦ seq.append(s, one(1)), 1000, none())
  b ← map(x ↦ \"abc\", xs)
  items ← iterate(s ↦ seq.append(s, one(1)), n, none())
  start ← ⟨a: xs ∥ b: b ∥ c: \"abc\" ∥ d: none() ∥ n: 0⟩
  match tryFold(step, start, items)
    Ok(s) → s.n + length(s.a) + length(s.b) + length(s.c) + length(s.d)
    Err(_) → -1
",
        100,
        |n| 2 * n + 2003,
    );
}

/// The sequence of one key in a map grows without copying what it holds.
#[test]
fn values_grow_inside_a_map() {
    let start = "start() → Map Int (Seq Int) ← c.mapFromEntries([(0, one(1))])
";
    linear(
        &format!(
            "{start}main(n: Int) → Int ←
  m ← iterate(m ↦ c.mapInsert(0, seq.append(c.mapGet(0, m), one(1)), m), n, start())
  length(c.mapGet(0, m))
"
        ),
        60,
        |n| n + 1,
    );
    // Through an Option, for a key that may be absent, and with many keys. A
    // value below 512 bytes is copied out of the arena and back, and the arena
    // is copied when it grows or is compacted: at most twice that each.
    for (keys, bytes) in [(1, 700), (1000, 2 * 2 * 512)] {
        linear(
            &format!(
                "{start}push(m: Map Int (Seq Int), i: Int) → Map Int (Seq Int) ←
  c.mapUpdate(i - quotient(i, {keys}) × {keys}, o ↦ Some(seq.append(getOr(o, none()), one(i))), m)
main(n: Int) → Int ←
  s ← iterate(s ↦ (push(s.0, s.1), s.1 + 1), n, (start(), 0))
  length(c.mapGet(0, s.0)) × 1000 + length(s.0)
"
            ),
            bytes,
            |n| (n / keys + 1) * 1000 + keys,
        );
    }
}

/// A value that has grown long in a map has an allocation of its own. The map
/// still knows that after it has moved because it got more keys, and releases it
/// in the end.
#[test]
fn a_long_value_stays_in_a_map_that_gets_more_keys() {
    linear(
        "main(n: Int) → Int ←
  long ← iterate(m ↦ c.mapInsert(0, seq.append(c.mapGet(0, m), one(1)), m), 1000, c.mapFromEntries([(0, none())]))
  m ← iterate(m ↦ c.mapInsert(length(m), none(), m), n, long)
  length(c.mapGet(0, m)) + length(m)
",
        100,
        |n| n + 1001,
    );
}

#[test]
fn values_grow_in_records_in_a_map() {
    // The other collection and the text of the record are not copied again,
    // except that a text is copied once out and once back.
    linear(
        "type Group ← ⟨name: String ∥ items: Seq String ∥ old: Seq Int ∥ n: Int⟩
word() → Seq String ← [\"word\"]
push(s: ⟨m: Map String Group ∥ n: Int⟩, i: Int) → ⟨m: Map String Group ∥ n: Int⟩ ←
  g ← c.mapGet(\"key\", s.m)
  next ← ⟨g ∥ items: seq.append(g.items, word()) ∥ n: g.n + 1⟩
  ⟨s ∥ m: c.mapInsert(\"key\", next, s.m) ∥ n: s.n + i⟩
main(n: Int) → Int ←
  old ← iterate(s ↦ seq.append(s, one(1)), 1000, none())
  ones ← iterate(s ↦ seq.append(s, one(1)), n, none())
  start ← ⟨m: c.mapFromEntries([(\"key\", ⟨name: \"abc\" ∥ items: word() ∥ old: old ∥ n: 0⟩)]) ∥ n: 0⟩
  s ← fold(push, start, ones)
  g ← c.mapGet(\"key\", s.m)
  length(g.items) + length(g.name) + length(g.old) + g.n + s.n
",
        700,
        |n| 3 * n + 1004,
    );
}

#[test]
fn values_grow_in_a_map_in_a_map() {
    let start = "type Inner ← Map Int (Seq Int)
start() → Map Int Inner ← c.mapFromEntries([(1, c.mapFromEntries([(2, one(0))]))])
";
    linear(
        &format!(
            "{start}push(m: Map Int Inner) → Map Int Inner ←
  inner ← c.mapGet(1, m)
  c.mapInsert(1, c.mapInsert(2, seq.append(c.mapGet(2, inner), one(1)), inner), m)
main(n: Int) → Int ←
  m ← iterate(push, n, start())
  length(c.mapGet(2, c.mapGet(1, m)))
"
        ),
        700,
        |n| n + 1,
    );
    linear(
        &format!(
            "{start}none2() → Inner ← c.mapFromEntries([(9, none())])
inner(o: Option Inner) → Option Inner ←
  Some(c.mapUpdate(2, p ↦ Some(seq.append(getOr(p, none()), one(1))), getOr(o, none2())))
main(n: Int) → Int ←
  m ← iterate(m ↦ c.mapUpdate(1, inner, m), n, start())
  length(c.mapGet(2, c.mapGet(1, m)))
"
        ),
        700,
        |n| n + 1,
    );
}

/// An older map, or the older value, is still read after the update.
#[test]
fn a_value_stays_in_a_map_that_is_read_again() {
    copies(
        "next(m: Map Int (Seq Int)) → Map Int (Seq Int) ←
  t ← c.mapInsert(0, seq.append(c.mapGet(0, m), one(1)), m)
  if length(c.mapGet(0, m)) > 1000000 then m else t
main(n: Int) → Int ←
  length(c.mapGet(0, iterate(next, n, c.mapFromEntries([(0, one(1))]))))
",
        8,
        |n| n + 1,
    );
}

#[test]
fn an_old_value_read_after_its_update_is_copied() {
    // The next state is the longer of both, so the old one is still needed.
    copies(
        "next(s: Seq Int) → Seq Int ←
  t ← seq.append(s, one(1))
  if length(s) > 1000000 then s else t
main(n: Int) → Int ← length(iterate(next, n, none()))
",
        8,
        |n| n,
    );
    copies(
        "type Pair ← ⟨old: Map Int Int ∥ new: Map Int Int⟩
next(p: Pair) → Pair ← ⟨old: p.new ∥ new: c.mapInsert(length(p.new), 1, p.new)⟩
main(n: Int) → Int ←
  m ← c.mapFromEntries([(0, 0)])
  p ← iterate(next, n, ⟨old: m ∥ new: m⟩)
  1000 * length(p.new) + length(p.old)
",
        16,
        |n| 1000 * (n + 1) + n,
    );
}

/// The result of an entry for each size, and what it did to blocks of rows:
/// rows moved to a larger one, keys hashed for an index, and bytes allocated.
fn rebuilt(body: &str, sizes: &[i64]) -> Vec<[usize; 4]> {
    let main = r#"
fn main() {
    for n in std::env::args().skip(1) {
        let (mut out, mut failure) = ([0u64; 1], [0u64; 18]);
        let (before, bytes) = (blocks::rebuilt(), blocks::traffic().1);
        assert_eq!(invoke(n.parse().unwrap(), &mut out, &mut failure), 0, "{failure:?}");
        let after = blocks::rebuilt();
        let bytes = blocks::traffic().1 - bytes;
        println!("{} {} {} {bytes}", out[0], after.0 - before.0, after.1 - before.1);
        assert_eq!(blocks::counts().2, 0);
    }
}"#;
    let (printed, ()) = fixture(body, main, sizes, |_| ());
    let words = |line: &str| line.split(' ').map(|word| word.parse().unwrap()).collect();
    let lines = printed.lines().map(words);
    lines.map(|line: Vec<_>| line.try_into().unwrap()).collect()
}

/// An older map that only another path reads is copied for each update, but the
/// copy has room. So the updates move no rows and hash only their own keys,
/// except once for each doubling (bn-1halv).
#[test]
fn updates_of_a_copied_map_build_no_index_again() {
    // Values of two words, updates of a map that one call copies and changes,
    // and texts.
    for (ty, update, keys) in [
        ("Map Int (Int, Int)", "c.mapInsert(k, (k, k), m)", 1),
        (
            "Map Int Int",
            "c.mapInsert(0 - k, 1, c.mapInsert(k + 1, k, m))",
            2,
        ),
        (
            "Map String String",
            "c.mapInsert(f\"b{k}\", \"b\", c.mapInsert(f\"a{k}\", f\"{k}\", m))",
            2,
        ),
    ] {
        let body = format!(
            "start : {ty} ← c.mapFromEntries([])
step(m: {ty}, k: Int) → {ty} ←
  next ← {update}
  if length(next) > 1000000 then m else next
main(n: Int) → Int ← length(fold(step, start, seq.range(1, n + 1)))
"
        );
        let sizes = [500, 1000];
        for (n, [length, moved, hashed, _]) in sizes.into_iter().zip(rebuilt(&body, &sizes)) {
            let entries = keys * n as usize;
            assert_eq!(length, entries, "{body}");
            assert!(moved < 2 * entries, "{n}: {moved} moved\n{body}");
            assert!(hashed < 5 * entries, "{n}: {hashed} hashed\n{body}");
        }
    }
}

/// A map that lost most of its entries is copied as a small one, although it
/// keeps its block (bn-1halv).
#[test]
fn a_map_that_shrank_is_copied_as_a_small_one() {
    let body = "start : Map Int (Int, Int) ← c.mapFromEntries([])
main(n: Int) → Int ←
  all ← fold((m, k) ↦ c.mapInsert(k, (k, k), m), start, seq.range(0, n))
  left ← fold((m, k) ↦ c.mapRemove(k, m), all, seq.range(10, n))
  fold((t, k) ↦ t + length(c.mapInsert(0 - k, (k, k), left)), 0, seq.range(1, n + 1)) + length(left)
";
    for n in [500, 2000] {
        let [[length, _, _, bytes]] = rebuilt(body, &[n]).try_into().unwrap();
        let n = n as usize;
        assert_eq!(length, 11 * n + 10);
        // A copy of 10 entries with room for as many takes less than 1.1 KB.
        assert!(bytes < 1500 * n, "{n}: {bytes}");
    }
}

/// Lower an entry and count its instructions, or return the refusal.
fn lowered(source: &str) -> Result<usize, String> {
    let dir = tempfile::tempdir().unwrap();
    let entry = dir.path().join("entry.tes");
    fs::write(&entry, format!("{HEAD}{source}")).unwrap();
    let linked = Project::load(&entry).unwrap().link().unwrap();
    linked
        .with_native_values(|checked, entry| {
            let module = checked.ssa();
            let body = module.functions[entry.0].body.as_ref().unwrap();
            let blocks = body.blocks.iter();
            blocks
                .map(|block| 1 + block.params.len() + block.instructions.len())
                .sum()
        })
        .map_err(|failure| failure.message.to_string())
}

/// If the search for last uses missed a read, an update would take an owner
/// that is still needed. Whatever path leads to the read, its name must then
/// be dead, so that the build is refused rather than wrong.
#[test]
fn a_missed_read_refuses_the_build() {
    let mut accepted = Vec::new();
    for body in [
        // Taken in one arm, read after the join.
        "main(n: Int) → Int ←\n  a ← one(n)\n  b ← if n > 1 then seq.append(a, one(2)) else none()\n  length(b) + length(a)\n",
        // Taken in the other arm, whose join is nested in another.
        "main(n: Int) → Int ←\n  a ← one(n)\n  b ← if n > 1 then (if n > 2 then none() else seq.append(a, one(2))) else none()\n  length(b) + sum(a)\n",
        // Taken in one arm of a match, read in a later step.
        "pick(n: Int) → Option Int ← if n > 1 then Some(n) else None\nmain(n: Int) → Int ←\n  a ← one(n)\n  b ← match pick(n)\n    Some(x) → seq.append(a, one(x))\n    None → none()\n  length(b) + sum(a)\n",
        // Moved out as the result of an arm.
        "main(n: Int) → Int ←\n  a ← one(n)\n  b ← if n > 1 then a else none()\n  c ← seq.append(b, one(3))\n  length(c) + sum(a)\n",
        // Taken by a loop's seed, read after the loop.
        "main(n: Int) → Int ←\n  a ← one(n)\n  b ← iterate(s ↦ seq.append(s, one(length(s))), n, a)\n  length(b) + sum(a)\n",
        // Taken inside a loop, read by the same iteration.
        "main(n: Int) → Int ←\n  iterate(s ↦ (seq.append(s.0, one(s.1)), s.1 + length(s.0)), n, (none(), 0)).1\n",
        // A table, through an arm.
        "main(n: Int) → Int ←\n  m ← c.mapFromEntries([(n, 1)])\n  t ← if n > 1 then c.mapInsert(2, 2, m) else m\n  length(c.mapEntries(t)) + length(c.mapEntries(m))\n",
        // A value moved out of a map that is read after the update.
        "main(n: Int) → Int ←\n  m ← c.mapFromEntries([(n, one(1))])\n  t ← c.mapInsert(n, seq.append(c.mapGet(n, m), one(2)), m)\n  length(c.mapGet(n, t)) + length(c.mapGet(n, m))\n",
        // The same key is read between the move and the update.
        "main(n: Int) → Int ←\n  m ← c.mapFromEntries([(n, one(1))])\n  s ← seq.append(c.mapGet(n, m), one(2))\n  t ← c.mapInsert(n, seq.append(s, c.mapGet(n, m)), m)\n  length(c.mapGet(n, t))\n",
        // The moved value itself is read again.
        "main(n: Int) → Int ←\n  m ← c.mapFromEntries([(n, one(1))])\n  s ← c.mapGet(n, m)\n  t ← c.mapInsert(n, seq.append(s, one(2)), m)\n  length(c.mapGet(n, t)) + sum(s)\n",
        // Another lane of the row is read again.
        "main(n: Int) → Int ←\n  m ← c.mapFromEntries([(n, (one(1), one(2)))])\n  p ← c.mapGet(n, m)\n  t ← c.mapInsert(n, (seq.append(p.0, one(2)), one(3)), m)\n  length(c.mapGet(n, t).0) + sum(p.1)\n",
        // Moved out in one arm, and the map is read after the join.
        "main(n: Int) → Int ←\n  m ← c.mapFromEntries([(n, one(1))])\n  t ← c.mapUpdate(n, o ↦ Some(seq.append(getOr(o, none()), one(2))), m)\n  length(c.mapGet(n, t)) + length(m)\n",
    ] {
        if let Err(refusal) = lowered(body) {
            panic!("{body}\n{refusal}");
        }
        super::uses::MISS_READS.set(true);
        let result = lowered(body);
        super::uses::MISS_READS.set(false);
        match result {
            Ok(_) => accepted.push(body),
            Err(refusal) => assert!(refusal.contains("ownership"), "{body}\n{refusal}"),
        }
    }
    assert!(accepted.is_empty(), "{}", accepted.join("\n"));
}

/// A step that took an owner from outside its loop would leave the next
/// iteration a dead or changed value. `hold` prevents that. Without it, the
/// back edge lacks an owner that the loop was entered with, and storage
/// verification has to refuse the program. A step whose result is the outer
/// owner itself copies it with or without a hold.
#[test]
fn a_loop_step_that_takes_an_outer_owner_is_refused() {
    let owners = "  a ← one(n)\n  t ← f\"{n} outer\"\n  m ← c.mapFromEntries([(n, one(1))])\n";
    let lower = |expr: &str, holds: bool| {
        super::lower::MISS_HOLDS.set(!holds);
        let result = lowered(&format!("main(n) : Int → Int ←\n{owners}  {expr}\n"));
        super::lower::MISS_HOLDS.set(false);
        result
    };
    for expr in [
        "length(fold((s, x) ↦ a, none(), [n, 2]))",
        "length(scan((s, x) ↦ a, none(), [n, 2]))",
        "length(scan((s, x) ↦ (a, a), (none(), none()), [n, 2]))",
    ] {
        let held = lower(expr, true).unwrap();
        assert_eq!(lower(expr, false), Ok(held), "{expr}");
    }
    let mut accepted = Vec::new();
    for expr in [
        // An update in place: a list, a text and a table.
        "fold((s, x) ↦ s + length(seq.append(a, one(x))), 0, [n, 2])",
        "length(fold((s, x) ↦ seq.append(a, one(x)), none(), [n, 2]))",
        "length(fold((s, x) ↦ f\"{t}{x}\", \"\", [n, 2]))",
        "length(fold((s, x) ↦ c.mapInsert(x, none(), m), c.mapFromEntries([(0, none())]), [n, 2]))",
        "length(scan((s, x) ↦ seq.append(a, one(x)), none(), [n, 2]))",
        "length(scan((s, x) ↦ s + length(seq.append(a, one(x))), 0, [n, 2]))",
        "length(scan((s, x) ↦ f\"{t}{x}\", \"\", [n, 2]))",
        "length(scan((s, x) ↦ c.mapInsert(x, none(), m), c.mapFromEntries([(0, none())]), [n, 2]))",
        // The owner itself becomes the state in one arm.
        "length(fold((s, x) ↦ if x > 1 then a else s, none(), [n, 2]))",
        "length(scan((s, x) ↦ if x > 1 then a else s, none(), [n, 2]))",
        // A value moves out of an outer table and back.
        "fold((s, x) ↦ s + length(c.mapInsert(n, seq.append(c.mapGet(n, m), one(x)), m)), 0, [n, 2])",
        "length(scan((s, x) ↦ (x, length(c.mapInsert(n, seq.append(c.mapGet(n, m), one(x)), m))), (0, 0), [n, 2]))",
        // The other loops.
        "length(iterate(s ↦ seq.append(a, one(length(s))), n, none()))",
        "length(map(x ↦ seq.append(a, one(x)), [n, 2]))",
    ] {
        if let Err(refusal) = lower(expr, true) {
            panic!("{expr}\n{refusal}");
        }
        match lower(expr, false) {
            Ok(_) => accepted.push(expr),
            Err(refusal) => assert!(
                refusal.contains("incoming edges disagree on live owners"),
                "{expr}\n{refusal}"
            ),
        }
    }
    assert!(accepted.is_empty(), "{}", accepted.join("\n"));
}

/// Neither joins nor failures multiply with the owners that live across them.
#[test]
fn code_size_adds_owners_and_branches() {
    let size = |branches: usize, owners: usize| {
        let mut body = String::from("main(n: Int) → Int ←\n  a0 ← n\n");
        for owner in 0..owners {
            writeln!(body, "  k{owner} ← one(n)").unwrap();
        }
        for at in 0..branches {
            let next = at + 1;
            writeln!(
                body,
                "  a{next} ← if a{at} > {at} then a{at} - 1 else a{at} + 2"
            )
            .unwrap();
        }
        write!(body, "  a{branches}").unwrap();
        for owner in 0..owners {
            write!(body, " + sum(k{owner})").unwrap();
        }
        lowered(&body).unwrap()
    };
    let [small, branches, owners, both] =
        [(5, 5), (65, 5), (5, 35), (65, 35)].map(|(b, o)| size(b, o));
    // With 60 more branches and 30 more owners, one word for each pair would
    // add at least 1,800.
    assert!(
        both + small <= branches + owners + 60,
        "{small} {branches} {owners} {both}"
    );
}

/// Each push copies its chunk once, and growth by about a quarter moves each
/// byte less than seven times more, wherever the builder is kept.
#[test]
fn byte_builders_grow_in_place() {
    linear(
        "push(s: Result bytes.Builder bytes.Error) → Result bytes.Builder bytes.Error ←
  held ← s?
  bytes.append(held, encodeUtf8(\"x\"))
main(n: Int) → Int ← match iterate(push, n, bytes.builder(n))
  Ok(s) → length(bytes.finish(s))
  Err(_) → -1
",
        8,
        |n| n,
    );
    // In a record that tryFold returns inside a Result, as `std.csv` keeps it.
    linear(
        "type State ← ⟨n: Int ∥ held: bytes.Builder⟩
type Outer ← ⟨total: Int ∥ state: State⟩
push(o: Outer, x: Int) → Result Outer bytes.Error ←
  held ← bytes.append(o.state.held, encodeUtf8(\"12345678\"))?
  Ok(⟨total: o.total + x ∥ state: ⟨o.state ∥ held: held ∥ n: o.state.n + 1⟩⟩)
main(n: Int) → Int ←
  items ← iterate(s ↦ seq.append(s, one(1)), n, none())
  match bytes.builder(8 × n)
    Err(_) → -1
    Ok(b) → match tryFold(push, ⟨total: 0 ∥ state: ⟨n: 0 ∥ held: b⟩⟩, items)
      Ok(o) → length(bytes.finish(o.state.held)) + o.total + o.state.n
      Err(_) → -2
",
        8 * 8 + 40,
        |n| 10 * n,
    );
    // Large chunks, up to 256 MiB in all.
    let body = "block() → String ← fold((s, i) ↦ f\"{s}{s}\", \"x\", [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16])
push(s: Result bytes.Builder bytes.Error, chunk: Bytes) → Result bytes.Builder bytes.Error ←
  held ← s?
  bytes.append(held, chunk)
main(n: Int) → Int ←
  chunk ← block()
  match iterate(s ↦ push(s, encodeUtf8(chunk)), n, bytes.builder(65536 × n))
    Ok(s) → length(bytes.finish(s))
    Err(_) → -1
";
    for (n, run) in [64, 512, 4096]
        .into_iter()
        .zip(traffic(body, &[64, 512, 4096]))
    {
        assert_eq!(run.result, 65536 * n);
        assert!(run.copied <= 8 * 65536 * n as usize, "{n}: {run:?}");
    }
}

/// Members of an array grow one list, and each object closes over its own.
#[test]
fn json_is_read_and_written_in_linear_time() {
    linear(
        "limits() → json.Limits ← ⟨bytes: 1000000000 ∥ depth: 9 ∥ nodes: 1000000000 ∥ tokenBytes: 99⟩
wrap(texts: Seq String) → Result String text.Error ← text.join(1000000000, \",\", texts)
again(all: String) → Int ←
  match json.decodeText(f\"[{all}]\", limits())
    Err(e) → 0 - e.byteOffset
    Ok(value) →
      match json.encode(value, limits())
        Ok(out) → length(encodeUtf8(out)) - length(encodeUtf8(all))
        Err(e) → 0 - e.byteOffset
main(n: Int) → Int ←
  items ← iterate(s ↦ seq.append(s, one(1)), quotient(n, 10), none())
  match wrap(map(_ ↦ \"{\\\"a\\\":[1,true]}\", items))
    Ok(all) → again(all)
    Err(_) → 0
",
        800,
        |_| 2,
    );
}

/// A literal that is appended is written straight into the sequence, so only
/// growth copies anything.
#[test]
fn appended_literals_are_written_in_place() {
    linear(
        "type Item ← ⟨name: String ∥ size: Int⟩
noItems() → Seq Item ← []
single(item: Item) → Seq Item ← [item]
main(n: Int) → Int ←
  items ← iterate(s ↦ seq.append(s, single(⟨name: \"ab\" ∥ size: length(s)⟩)), n, noItems())
  length(items) + items[n - 1].size
",
        3 * 24,
        |n| 2 * n - 1,
    );
}

/// A conditional lends a view of a text that a step only reads, and copies one
/// from a sequence that a later step extends in place.
#[test]
fn conditionals_lend_views_unless_their_owner_grows() {
    let names = "upTo(n: Int) → Seq Int ← iterate(s ↦ seq.append(s, one(length(s))), n, none())
names() → Seq String ← map(n ↦ f\"0123456789{n}\", upTo(100))
get(all: Seq String, i: Int) → Result String String ←
  match i - quotient(i, 200) × 200
    at if at < 100 → Ok(all[at])
    _ → Ok(\"01234567890\")
";
    // The numbers of the loop cost 40 bytes each, as above.
    linear(
        &format!(
            "{names}main(n: Int) → Int ←
  all ← names()
  fold((sum, i) ↦ count(all, sum, i), 0, upTo(n))
count(all: Seq String, sum: Int, i: Int) → Int ←
  match get(all, i)
    Ok(name) → if length(name) > 0 then sum + 1 else sum
    Err(_) → 0
"
        ),
        40,
        |n| n,
    );
    linear(
        &format!(
            "{names}main(n: Int) → Int ←
  s ← iterate(s ↦ grow(s), n, names())
  length(s)
grow(s: Seq String) → Seq String ←
  last ← if length(s) > 5 then s[length(s) - 1] else \"\"
  seq.append(s, [last])
"
        ),
        200,
        |n| n + 100,
    );
}

/// `mapErr` passes on what it does not change as a view too, whether the result
/// is Ok or Err. It copies as many bytes as a program without it.
#[test]
fn mapped_errors_lend_what_they_pass_on() {
    let program = |found: &str, map: &str| {
        format!(
            "long(k: Int) → String ← iterate(s ↦ f\"{{s}}0123456789\", 100, f\"{{k}}\")
pick(all: Seq String, i: Int) → Result String (Int, String) ← {found}
count(all: Seq String, sum: Int, i: Int) → Int ←
  match pick(all, i){map}
    Ok(name) → sum + length(name)
    Err((n, name)) → sum + length(name) + n - n
main(n: Int) → Int ←
  all ← map(long, seq.range(0, 2))
  fold((sum, i) ↦ count(all, sum, i), 0, seq.range(0, n))
"
        )
    };
    for found in ["Ok(all[1])", "Err((i, all[1]))"] {
        let sizes = [100, 1000];
        let plain = traffic(&program(found, ""), &sizes);
        let mapped = traffic(
            &program(found, " → mapErr(((n, name)) ↦ (n + 1, name))"),
            &sizes,
        );
        for ((n, plain), mapped) in sizes.into_iter().zip(plain).zip(mapped) {
            assert_eq!([plain.result, mapped.result], [1001 * n; 2], "{found}");
            assert_eq!(
                (mapped.copied, mapped.allocated),
                (plain.copied, plain.allocated),
                "{found} {n}"
            );
        }
        // One copy of each text would be ten times as much.
        let [small, large] = &traffic(
            &program(found, " → mapErr(((n, name)) ↦ (n + 1, name))"),
            &sizes,
        )[..] else {
            unreachable!()
        };
        assert!(
            large.copied - small.copied < 100 * 900,
            "{small:?} {large:?}"
        );
    }
    // The list grows later. Lending would make each step copy all of it.
    linear(
        "tail(s: Seq String) → Result String Int ← Ok(s[length(s) - 1])
grow(s: Seq String) → Seq String ←
  last ← tail(s) → mapErr(n ↦ n + 1)
  next ← match last
    Ok(text) → text
    Err(_) → \"\"
  seq.append(s, [next])
main(n: Int) → Int ← length(iterate(grow, n, [\"0123456789\"]))
",
        200,
        |n| n + 1,
    );
}

fn copies_no_more(body: &str) {
    let shared = &traffic(body, &[1000])[0];
    super::shared::EXPAND.set(true);
    let expanded = &traffic(body, &[1000])[0];
    super::shared::EXPAND.set(false);
    assert_eq!(shared.result, expanded.result, "{body}");
    assert!(
        shared.copied <= expanded.copied && shared.allocated <= expanded.allocated,
        "{shared:?}\n{expanded:?}\n{body}"
    );
}

/// A shared body copies no more than the code of its caller would. That lends a
/// view of an argument, and copies an owner that later steps use.
#[test]
fn shared_bodies_copy_no_more_than_their_callers() {
    let terms: Vec<_> = (1..12).map(|n| format!("{n} * (k + {n})")).collect();
    let work = terms.join(" + ");
    let program = |ty: &str, value: &str, used: &str| {
        let small = match ty {
            "Bytes" => "encodeUtf8(\"k\")",
            "String" => "\"k\"",
            _ => "one(1)",
        };
        format!(
            "put(k: Int, v: {ty}) → Int ←
  y ← {work}
  z ← if k > 9 then v else v
  length(c.mapInsert(k, v, c.mapFromEntries([(-1, {small})]))) + {used} + y - y
turn(k: Int) → Int ←
  v ← {value}
  put(k, v) + put(k + 1, v)
main(n: Int) → Int ← fold((sum, k) ↦ sum + turn(k), 0, seq.range(0, n))
"
        )
    };
    let text = "f\"0123456789 0123456789 0123456789 {k}\"";
    let cases = [
        program("Bytes", &format!("encodeUtf8({text})"), "length(z)"),
        program("Bytes", &format!("encodeUtf8({text})"), "0"),
        program("String", text, "length(f\"{z}{\"t\"}\")"),
        program("String", text, "length(iterate(s ↦ f\"{s}ab\", 3, z))"),
        program(
            "Seq Int",
            "seq.append(one(k), one(2))",
            "length(seq.append(z, one(k)))",
        ),
    ];
    cases.iter().for_each(|body| copies_no_more(body));
}

/// A conditional copies an owner that it returns, and the next step can append
/// to the copy in place. It lends a view.
#[test]
fn shared_bodies_copy_the_owners_that_an_arm_returns() {
    let terms: Vec<_> = (1..12).map(|n| format!("{n} * (k + {n})")).collect();
    let work = terms.join(" + ");
    let program = |value: &str| {
        format!(
            "put(v: String, k: Int) → Int ←
  y ← {work}
  t ← f\"{{if k < 0 then \"t\" else v}}{{f\"{{k}}-{{k}}\"}}\"
  length(t) + length(v) + y - y
turn(v: String, k: Int) → Int ← put({value}, k) + put({value}, k + 1)
main(n: Int) → Int ← fold((sum, k) ↦ sum + turn(f\"ab{{k}}\", k), 0, seq.range(0, n))
"
        )
    };
    copies_no_more(&program("f\"{v}{k}\""));
    copies_no_more(&program("v"));
    copies_no_more(&program("slice(1, 3, v)"));
}

/// Code that knows that a text is empty does not copy it.
#[test]
fn shared_bodies_do_not_copy_nothing() {
    let terms: Vec<_> = (1..12).map(|n| format!("{n} * (k + {n})")).collect();
    let work = terms.join(" + ");
    let nothing = |part: &str| {
        format!(
            "put(k: Int, v: String) → Int ←
  y ← {work}
  length({part}) + y - y
main(n: Int) → Int ← fold((sum, k) ↦ sum + put(k, \"\") + put(k + 1, \"\"), 0, seq.range(0, n))
"
        )
    };
    // One body calls another one with what it got.
    let nested = format!(
        "last(k: Int, v: String) → Int ←
  y ← {work}
  length(f\"{{v}}{{k}}\") + y - y
put(k: Int, v: String) → Int ← last(k, v) + last(k + 1, v)
main(n: Int) → Int ← fold((sum, k) ↦ sum + put(k, \"\") + put(k + 1, \"\"), 0, seq.range(0, n))
"
    );
    copies_no_more(&nothing("f\"{v}{k}\""));
    copies_no_more(&nothing("f\"{v}-{k}\""));
    copies_no_more(&nested);
    let kept = |ty: &str, empty: &str, longer: &str| {
        format!(
            "put(v, k) ←
  y ← {work}
  length({longer}) + y - y
turn(e: {ty}, k: Int) → Int ←
  a ← put(e, k)
  b ← put(e, k + 1)
  a + b + length(e)
main(n: Int) → Int ← fold((sum, k) ↦ sum + turn({empty}, k), 0, seq.range(0, n))
"
        )
    };
    copies_no_more(&kept("Seq Int", "none()", "seq.append(v, one(k))"));
    copies_no_more(&kept("String", "\"\"", "f\"{v}{k}\""));
    copies_no_more(&kept(
        "Seq Int",
        "none()",
        "iterate(s ↦ seq.append(s, one(k)), 2, v)",
    ));
    copies_no_more(&kept(
        "Seq Int",
        "none()",
        "c.mapGet(k, c.mapFromEntries([(k, v)]))",
    ));
}

/// A conditional lends views of the same text. In a shared body they can be
/// two arguments, which look like views of two texts.
#[test]
fn shared_bodies_do_not_copy_two_views_of_one_text() {
    let terms: Vec<_> = (1..12).map(|n| format!("{n} * (k + {n})")).collect();
    let work = terms.join(" + ");
    let program = |a: &str, b: &str| {
        format!(
            "pick(a: String, b: String, k: Int) → Int ←
  y ← {work}
  t ← if k > 3 then slice(0, 5, a) else slice(1, 7, b)
  length(t) + y - y
turn(v: Seq String, k: Int) → Int ← pick({a}, {b}, k) + pick({a}, {b}, k + 1)
main(n: Int) → Int ← fold((sum, k) ↦ sum + turn([\"0123456789\", f\"0123456789{{k}}\"], k), 0, seq.range(0, n))
"
        )
    };
    copies_no_more(&program("v[0]", "v[1]"));
    // A constant can be lent together with any view.
    copies_no_more(&program("\"0123456789\"", "v[1]"));
    copies_no_more(&program("slice(0, 9, v[1])", "slice(1, 11, v[1])"));
}

/// A conditional lends a constant, also if a later step appends to it.
#[test]
fn shared_bodies_do_not_copy_constants() {
    let terms: Vec<_> = (1..12).map(|n| format!("{n} * (k + {n})")).collect();
    let work = terms.join(" + ");
    let program = |value: &str| {
        format!(
            "pick(v, k) ←
  y ← {work}
  t ← if y > k then v else \"x\"
  length(t) + y - y
turn(v, k) ←
  a ← pick(v, k + 1)
  b ← pick(v, k + 2)
  a + b + length(f\"{{v}}{{k}}\")
main(n: Int) → Int ← fold((sum, k) ↦ sum + turn({value}, k), 0, seq.range(0, n))
"
        )
    };
    copies_no_more(&program("\"0123456789abcdef\""));
    copies_no_more(&program("f\"0123456789abcdef{k}\""));
}

/// Loops of a caller and of the body that it calls join as if the body were
/// written in place, so nothing stores the sequence between them.
#[test]
fn shared_bodies_do_not_store_what_joined_loops_would_not() {
    let terms: Vec<_> = (1..12).map(|n| format!("{n} * (k + {n})")).collect();
    let work = terms.join(" + ");
    let program = |body: &str, turn: &str| {
        format!(
            "part(v, k) ←
{body}
turn(xs, k) : Seq Int × Int → Int ←
{turn}
main(n) : Int → Int ←
  xs ← seq.range(n, n + 9)
  fold((sum, k) ↦ sum + turn(xs, k), 0, seq.range(0, n))
"
        )
    };
    let first = format!(
        "  b ← map(x ↦ x + 1, v)
  t ← fold((t, x) ↦ t + x, 0, b)
  t + {work}"
    );
    let last = format!("  y ← {work}\n  map(x ↦ x + y, v)");
    let before = "  p ← part(map(x ↦ x + k, xs), k)
  p + part(map(x ↦ x + 2, xs), k)";
    // Every step of this one is in a loop between two of the caller.
    let middle = format!("  map(x ↦ x + {}, v)", work.replace('k', "x"));
    let around = "  a ← part(map(x ↦ x + 1, xs), k)
  p ← fold((t, x) ↦ t + x, 0, a)
  c ← part(map(x ↦ x + 2, xs), k)
  p + fold((t, x) ↦ t + x, 0, c) + length(xs)";
    let after = "  a ← part(xs, k)
  p ← fold((t, x) ↦ t + x, 0, a)
  c ← part(xs, k + 1)
  p + fold((t, x) ↦ t + x, 0, c) + length(xs)";
    for (body, turn) in [(&first, before), (&last, after), (&middle, around)] {
        copies_no_more(&program(body, turn));
    }
}

/// The caller can append to what a call returns in place, also if that is what
/// it passed.
#[test]
fn shared_bodies_do_not_return_their_arguments_as_views() {
    let terms: Vec<_> = (1..12).map(|n| format!("{n} * (k + {n})")).collect();
    let work = terms.join(" + ");
    let program = |ty: &str, value: &str, longer: &str| {
        format!(
            "same(v, k) ←
  y ← {work}
  ⟨v: Some(v) ∥ n: y⟩
both(v: {ty}, w: {ty}, k: Int) → Int ←
  r ← same(v, k)
  n ← length(v)
  s ← same(w, k + 1)
  m ← length(w)
  a ← match r.v
    Some(x) → length({longer})
    None → 0
  b ← match s.v
    Some(x) → length({longer})
    None → 0
  a + b + n + m
main(n: Int) → Int ← fold((sum, k) ↦ sum + both({value}, {value}, k), 0, seq.range(0, n))
"
        )
    };
    copies_no_more(&program(
        "String",
        "f\"0123456789abcdef{k}\"",
        "f\"{x}{k}\"",
    ));
    copies_no_more(&program(
        "Seq Int",
        "iterate(s ↦ seq.append(s, one(k)), 9, none())",
        "seq.append(x, one(k))",
    ));
}

/// Whether a body lends a view can depend on what follows a call around it.
#[test]
fn calls_inside_equal_bodies_can_differ() {
    let terms: Vec<_> = (1..12).map(|n| format!("{n} * (k + {n})")).collect();
    let work = terms.join(" + ");
    let program = |first: &str, second: &str| {
        format!(
            "type T ← ⟨v: String ∥ n: Int⟩
inner(v: String, k: Int) → T ←
  y ← {work}
  t ← f\"{{y}}{{v}}\"
  q ← if y > k then slice(0, 5, t) else \"x\"
  ⟨v: t ∥ n: length(q)⟩
outer(v: String, k: Int) → T ←
  a ← inner(v, k)
  b ← inner(a.v, k + 1)
  ⟨v: b.v ∥ n: a.n + b.n⟩
first(k: Int) → Int ←
  r ← outer(\"0123456789\", k)
  length({first}) + r.n
second(k: Int) → Int ←
  r ← outer(\"0123456789\", k)
  length({second}) + r.n
main(n: Int) → Int ← fold((sum, k) ↦ sum + first(k) + second(k), 0, seq.range(0, n))
"
        )
    };
    let [grown, viewed] = ["f\"{r.v}{k}\"", "r.v"];
    copies_no_more(&program(grown, viewed));
    copies_no_more(&program(viewed, grown));
}

/// A body updates in place what the caller's own code would, and nothing else.
#[test]
fn shared_bodies_update_what_their_callers_would() {
    let terms: Vec<_> = (1..12).map(|n| format!("{n} * (k + {n})")).collect();
    let work = terms.join(" + ");
    let program = |turn: &str, table: &str| {
        format!(
            "add(v, k) ←
  y ← {work}
  seq.append(v, one(y))
turn(t: Map String (Seq Int), k: Int) → Map String (Seq Int) ← {turn}
main(n: Int) → Int ← length(c.mapGet(\"a\", fold((t, k) ↦ {table}, c.mapFromEntries([(\"a\", one(3))]), seq.range(0, quotient(n, 10)))))
"
        )
    };
    let get = "c.mapGet(\"a\", t)";
    // A value moves out of its table, and back.
    let nested = format!("c.mapInsert(\"a\", add(add({get}, k), k + 1), t)");
    copies_no_more(&program(&nested, "turn(t, k)"));
    // A value that a body returned moves out of its table like any other.
    for result in [
        "c.mapGet(\"a\", t)",
        "slice(0, length(c.mapGet(\"a\", t)), c.mapGet(\"a\", t))",
    ] {
        copies_no_more(&format!(
            "get(t, k) ←
  y ← {work}
  ⟨v: Some({result}) ∥ n: y⟩
grow(o, t, k) : Option (Seq Int) × Map String (Seq Int) × Int → Map String (Seq Int) ← match o
  Some(v) → c.mapInsert(\"a\", seq.append(v, one(k)), t)
  None → t
{}",
            program(
                "grow(get(grow(get(t, k).v, t, k), k + 1).v, grow(get(t, k).v, t, k), k)",
                "turn(t, k)"
            )
        ));
    }
    // The next turn of the loop reads the value again.
    let kept = format!("if length(add({get}, k)) = length(add({get}, k + 1)) then t else t");
    copies_no_more(&program(&kept, "turn(t, k)"));
    // The table itself is updated by a body.
    let single = format!("c.mapInsert(\"a\", add({get}, k), t)");
    copies_no_more(&program(&single, "turn(turn(t, k), k + 1)"));
}

/// The caller knows what a returned view keeps alive.
#[test]
fn shared_bodies_return_views_that_cost_nothing() {
    let terms: Vec<_> = (1..12).map(|n| format!("{n} * (k + {n})")).collect();
    let work = terms.join(" + ");
    let program = |ty: &str, value: &str, part: &str, first: &str, last: &str| {
        format!(
            "part(v, k) ←
  y ← {work}
  ⟨v: Some({part}) ∥ n: y⟩
size(o: Option String) → Int ← match o
  Some(t) → length(t)
  None → 0
turn(v: {ty}, k: Int) → Int ←
  a ← part(v, k)
  b ← part(v, k + 1)
  m ← {first}
  n ← {last}
  m + n
main(n: Int) → Int ← fold((sum, k) ↦ sum + turn({value}, k), 0, seq.range(0, n))
"
        )
    };
    let text = "f\"0123456789abcdef{k}\"";
    let sizes = "size(a.v) + size(b.v)";
    for (first, last) in [
        (sizes, "length(v)"),
        (sizes, "length(f\"{v}{k}\")"),
        ("length(f\"{v}{k}\")", sizes),
    ] {
        copies_no_more(&program("String", text, "slice(1, 9, v)", first, last));
    }
    let texts = "[f\"0123456789{k}\", \"ab\"]";
    for (first, last) in [
        (sizes, "length(seq.append(v, [\"c\"]))"),
        ("length(seq.append(v, [\"c\"]))", sizes),
    ] {
        copies_no_more(&program("Seq String", texts, "v[0]", first, last));
    }
}

/// Rows that nothing reads again are sorted and reversed without a copy of
/// what they hold.
#[test]
fn sorting_moves_rows_that_nothing_reads_again() {
    let program = |body: &str| {
        format!(
            "type Row ← ⟨name: String ∥ key: Int⟩
rows(n: Int, long: String) → Seq Row ← map(i ↦ ⟨name: f\"{{long}}{{i}}\" ∥ key: 0 - i⟩, seq.range(0, n))
main(n: Int) → Int ←
  all ← rows(n, iterate(s ↦ f\"{{s}}0123456789\", 100, \"\"))
  {body}
"
        )
    };
    let copied = |body: &str, result: i64| {
        let sizes = [100, 1_000];
        let runs = traffic(&program(body), &sizes);
        assert_eq!(runs[1].result, result, "{body}");
        (runs[1].copied - runs[0].copied) / 900
    };
    let built = copied("all[1].key + length(all[7].name)", 1_000);
    for (sorted, key) in [
        ("sortBy(map(row ↦ row.key, all), all)", -998),
        ("reverse(all)", -998),
    ] {
        let once = copied(
            &format!("sorted ← {sorted}\n  sorted[1].key + length(sorted[7].name)"),
            key + 1_003,
        );
        assert!(once < built + 200, "{sorted}: {built}, then {once}");
        // The rows are read again, so the sorted ones are a copy.
        let kept = copied(
            &format!("sorted ← {sorted}\n  sorted[1].key + length(all[7].name)"),
            key + 1_001,
        );
        assert!(kept > built + 1_000, "{sorted}: {built}, then {kept}");
    }
}

/// Loops over the same items store nothing between them, also if their bodies
/// read bytes, call helpers or match on numbers.
#[test]
fn loops_that_read_bytes_store_nothing_between_them() {
    let program = |result: &str| {
        format!(
            "tag(data: Bytes, at: Int, code: Int) → Int ←
  match code
    34 → beside(data, at)
    44 | 10 if at > 0 → at
    _ → -1
beside(data: Bytes, at: Int) → Int ←
  match ()
    _ if at + 1 ≥ length(data) → 0
    _ → toInt(data[at + 1])
main(n: Int) → Int ←
  data ← bytes.fromSeq(map(i ↦ toU8(i - quotient(i, 50) * 50), seq.range(0, n)))
  {result}
"
        )
    };
    let read = "codes ← map(byte ↦ toInt(byte), bytes.toSeq(data))
  places ← scan((at, _) ↦ at + 1, -1, codes)
  tags ← map(at ↦ tag(data, at, codes[at]), places)
  fold((count, tag) ↦ if tag = -1 then count else count + 1, 0, tags)";
    let sizes = [TEN_K];
    let [plain, joined] = ["length(data)", read].map(|result| traffic(&program(result), &sizes));
    // The quote, the comma and the newline of every fifty bytes.
    assert_eq!(joined[0].result, 3 * TEN_K / 50);
    assert_eq!(joined[0].allocated, plain[0].allocated);
}

/// Texts are joined with one copy of each, also when the first is only lent.
#[test]
fn joining_texts_copies_each_once() {
    let program = |joined: &str| {
        format!(
            "part(all: String, at: Int) → String ←
  match text.sliceBytes(all, at, at + 100)
    Ok(found) → found
    Err(_) → \"\"
main(n: Int) → Int ←
  all ← iterate(s ↦ f\"{{s}}ab\", 100, \"\")
  iterate(sum ↦ turn(all, sum), n, 0)
turn(all: String, sum: Int) → Int ←
  at ← quotient(sum, 1000000000000)
  sum + length({joined})
"
        )
    };
    for (joined, length) in [
        ("f\"{part(all, at)}!\"", 101),
        ("f\"{part(all, at)}{part(all, at + 1)}\"", 200),
        ("f\"<{part(all, at)}>\"", 102),
    ] {
        let sizes = [100, 1_000];
        let runs = traffic(&program(joined), &sizes);
        for (&n, run) in sizes.iter().zip(&runs) {
            assert_eq!(run.result, length * n, "{joined}");
        }
        let copied = (runs[1].copied - runs[0].copied) / 900;
        // The fixture counts the text before an extension as moved.
        assert!(copied <= 3 * length as usize, "{joined}: {runs:?}");
        let allocated = (runs[1].allocated - runs[0].allocated) / 900;
        assert!(allocated <= 3 * length as usize, "{joined}: {runs:?}");
    }
}

/// Joining the pieces of a split makes the new text alone. A list of 1,000
/// pieces would allocate 16 bytes for each.
#[test]
fn replacing_text_does_not_build_the_pieces() {
    let replace = "main(n: Int) → Int ←
  source ← iterate(s ↦ f\"{s}ab\", 1000, \"\")
  iterate(sum ↦ sum + length(text.replaceAll(source, if sum < 0 then \"b\" else \"a\", \"c\")), n, 0)
";
    let sizes = [100, 1_000];
    let runs = traffic(replace, &sizes);
    for (&n, run) in sizes.iter().zip(&runs) {
        assert_eq!(run.result, 2_000 * n);
    }
    let each = (runs[1].allocated - runs[0].allocated) / 900;
    assert!((2_000..4_000).contains(&each), "{runs:?}");
}

/// A text made for a row is written into the rows, with no allocation of its
/// own. Short texts take another path than long ones.
#[test]
fn replaced_texts_are_written_into_their_rows() {
    let program = |size: usize, item: &str| {
        let part = "ab".repeat(size / 2);
        format!(
            "main(n: Int) → Int ←
  made ← map(i ↦ {}, seq.range(0, n))
  fold((sum, x) ↦ sum + length(x), 0, made)
",
            item.replace('@', &format!("\"{part}\""))
        )
    };
    for size in [10, 100] {
        let [kept, replaced] = ["@", "text.replaceAll(@, \"b\", \"c\")"]
            .map(|item| traffic(&program(size, item), &[TEN_K]));
        assert_eq!(replaced[0].result, size as i64 * TEN_K);
        assert_eq!(replaced[0].allocated, kept[0].allocated, "{size}");
        assert_eq!(replaced[0].copied, kept[0].copied, "{size}");
    }
}

/// A part of a text is lent, although a later match reads the value that holds
/// the text.
#[test]
fn conditionals_lend_parts_of_a_text() {
    linear(
        "type Held ← Whole(String) | Nothing
part(held: Held, at: Int) → String ←
  match held
    Whole(all) →
      match text.sliceBytes(all, at, at + 100)
        Ok(found) → found
        Err(_) → \"\"
    Nothing → \"\"
main(n: Int) → Int ←
  held ← if n > 0 then Whole(iterate(s ↦ f\"{s}ab\", 100, \"\")) else Nothing()
  iterate(sum ↦ sum + length(part(held, quotient(sum, 200) - quotient(sum, 20000) × 100)) + length(part(held, 7)), n, 0)
",
        // Only building the text copies anything.
        1,
        |n| 200 * n,
    );
}

/// A text that a loop appends to grows in place, wherever it is kept.
#[test]
fn texts_grow_in_place() {
    linear(
        "main(n: Int) → Int ← length(iterate(s ↦ f\"{s}ab\", n, \"\"))\n",
        2 * 8,
        |n| 2 * n,
    );
    // Every kind of part, and two texts that grow at the same time.
    linear(
        "type Both ← ⟨left: String ∥ right: String ∥ n: Int⟩
grow(b: Both, i: Int) → Both ←
  digit ← i - quotient(i, 10) × 10
  three ← digit = 3
  mark ← 'é'
  first ← b.n = 0
  ⟨left: f\"{b.left}{digit}, {three}{mark}\" ∥ right: f\"{b.right}{first}\" ∥ n: b.n + 1⟩
main(n: Int) → Int ←
  both ← fold(grow, ⟨left: \"\" ∥ right: \"\" ∥ n: 0⟩, iterate(s ↦ seq.append(s, one(length(s))), n, none()))
  length(both.left) + length(both.right)
",
        400,
        |n| {
            let threes = n / 10;
            // \"3, trueé\" is one character shorter than \"0, falseé\".
            9 * n - threes + 5 * n - 1
        },
    );
}

/// The old text is read again after the append.
#[test]
fn an_older_text_keeps_its_contents() {
    copies(
        "type Kept ← ⟨text: String ∥ sizes: Int⟩
main(n: Int) → Int ←
  kept ← iterate(k ↦ keep(k), n, ⟨text: \"\" ∥ sizes: 0⟩)
  kept.sizes
keep(k: Kept) → Kept ←
  next ← f\"{k.text}x\"
  ⟨text: next ∥ sizes: k.sizes + length(next) - length(k.text)⟩
",
        1,
        |n| n,
    );
}

/// An unfinished row of a reader that keeps receiving chunks.
#[test]
fn a_reader_keeps_its_unfinished_row_in_place() {
    linear(
        "type Progress ← ⟨rows: Int ∥ reader: csv.Reader⟩
row(rows: Int, r: csv.Row) → Result Int csv.Error ← Ok(rows + length(r.fields))
feed(p: Progress, x: Int) → Result Progress csv.Error ←
  fed ← csv.feed(row, p.rows, p.reader, encodeUtf8(\"12345678\"))?
  Ok(⟨rows: fed.value ∥ reader: fed.reader⟩)
read(n: Int) → Result Int csv.Error ←
  items ← iterate(s ↦ seq.append(s, one(1)), n, none())
  start ← csv.start(⟨field: 8 × n ∥ row: 8 × n ∥ total: 9 × n⟩, slice(0, 0, [\"\"]))?
  begun ← csv.feed(row, 0, start, encodeUtf8(\"a\\n\"))?
  p ← tryFold(feed, ⟨rows: begun.value ∥ reader: begun.reader⟩, items)?
  csv.finish(row, p.rows, p.reader)
main(n: Int) → Int ← match read(n)
  Ok(rows) → rows
  Err(e) → 0 - e.byteOffset
",
        400,
        |_| 1,
    );
}

#[test]
fn an_older_byte_builder_keeps_its_bytes() {
    // The compiler does not know that this push succeeds, so `s` may be read.
    copies(
        "push(s: bytes.Builder) → bytes.Builder ← match bytes.append(s, encodeUtf8(\"x\"))
  Ok(next) → next
  Err(_) → s
main(n: Int) → Int ← match bytes.builder(n)
  Ok(s) → length(bytes.finish(iterate(push, n, s)))
  Err(_) → -1
",
        1,
        |n| n,
    );
    copies(
        "type Pair ← ⟨old: bytes.Builder ∥ new: bytes.Builder⟩
next(p: Pair) → Pair ← match bytes.append(p.new, encodeUtf8(\"x\"))
  Ok(new) → ⟨old: p.new ∥ new: new⟩
  Err(_) → p
main(n: Int) → Int ← match bytes.builder(n)
  Err(_) → -1
  Ok(s) →
    p ← iterate(next, n, ⟨old: s ∥ new: s⟩)
    1000 × length(bytes.finish(p.new)) + length(bytes.finish(p.old))
",
        1,
        |n| 1000 * n + n - 1,
    );
}

/// Refuse each allocation of a run in turn. The entry reports the operation
/// that needed it, and everything allocated before is released.
#[test]
fn refused_conversions_of_bytes_release_what_they_hold() {
    let body = "main(n: Int) → Int ←
  parts ← map(i ↦ bytes.fromSeq(map(x ↦ toU8(x), [i, n, 7])), [1, 2, 3])
  length(bytes.toSeq(seq.concat(parts)))
";
    let main = r#"
use std::{alloc::{GlobalAlloc, Layout, System}, sync::atomic::{AtomicIsize, AtomicUsize, Ordering::Relaxed}};
struct Refusing;
static LEFT: AtomicUsize = AtomicUsize::new(usize::MAX);
static LIVE: AtomicIsize = AtomicIsize::new(0);
unsafe impl GlobalAlloc for Refusing {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // Zero stays refused, so only one place can be the first.
        if LEFT.fetch_update(Relaxed, Relaxed, |left| match left {
            usize::MAX => Some(left),
            _ => left.checked_sub(1),
        }).is_err() {
            return std::ptr::null_mut();
        }
        LIVE.fetch_add(1, Relaxed);
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, address: *mut u8, layout: Layout) {
        LIVE.fetch_sub(1, Relaxed);
        unsafe { System.dealloc(address, layout) }
    }
}
#[global_allocator]
static ALLOCATOR: Refusing = Refusing;
fn main() {
    let (mut out, mut failure) = ([71], [0; 18]);
    let mut run = |allowed| {
        out = [71];
        let before = LIVE.load(Relaxed);
        LEFT.store(allowed, Relaxed);
        let status = invoke(200, &mut out, &mut failure);
        LEFT.store(usize::MAX, Relaxed);
        assert_eq!(LIVE.load(Relaxed), before, "after {allowed}");
        (status, out[0], failure[0])
    };
    assert_eq!(run(usize::MAX), (0, 9, 0));
    for allowed in 0.. {
        match run(allowed) {
            (0, 9, _) => break,
            (1, 71, site) => println!("{site}"),
            other => panic!("{other:?}"),
        }
    }
}"#;
    let (sites, operations) = fixture(body, main, &[], |module| {
        let sites = module.failure_sites.iter();
        sites
            .map(|site| (site.class, site.operation.to_string()))
            .collect::<Vec<_>>()
    });
    let refused: std::collections::BTreeSet<_> = sites
        .lines()
        .map(|site| {
            let (class, operation) = &operations[site.parse::<usize>().unwrap()];
            assert_eq!(*class, crate::FailureClass::HostAbort, "{operation}");
            operation.as_str()
        })
        .collect();
    for operation in ["bytePack", "byteUnpack", "concatSeq"] {
        assert!(refused.contains(operation), "{refused:?}");
    }
}
