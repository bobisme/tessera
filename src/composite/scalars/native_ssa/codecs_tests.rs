//! What the codecs of `std.schema` and `serializeSorted` do when the allocator
//! refuses.
use super::growth_tests::fixture_with;
use std::{collections::BTreeSet, path::Path};

/// Every codec, with documents that they accept and refuse.
const BODY: &str = r#"use std.schema
pub type Row ← ⟨x: Int ∥ s: String ∥ y: (F64, Bool) ∥ t: String⟩
  codec 3
main(n) : Int → Int ← total(trip(n)) + total(trip(-n)) + total(schema.parse(Row(), f"[2,[{n}]]"))
trip(n) : Int → Result Row String ←
  sign ← if n < 0 then "z" else "y"
  row ← schema.ingest(Row(), f"{{\"{sign}\":[1.5,true],\"s\":\"a text {n}\",\"x\":{n},\"t\":\"a longer text on the heap\"}}")?
  wire ← schema.print(Row(), row)?
  version ← schema.wireVersion(wire)?
  again ← schema.parse(Row(), wire)?
  Ok(⟨x: again.x + version ∥ s: again.s ∥ y: again.y ∥ t: row.t⟩)
total(r) : Result Row String → Int ←
  match r
    Ok(row) → row.x + length(row.s) + length(row.t)
    Err(error) → 1000 × length(error)
"#;

const MAIN: &str = r#"
use std::{alloc::{GlobalAlloc, Layout, System}, sync::atomic::{AtomicIsize, AtomicUsize, Ordering::Relaxed}};
struct Refusing;
static LEFT: AtomicUsize = AtomicUsize::new(usize::MAX);
static LIVE: AtomicIsize = AtomicIsize::new(0);
unsafe impl GlobalAlloc for Refusing {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // Only one allocation is refused, so the run may go on after it.
        let left = LEFT.load(Relaxed);
        if left != usize::MAX {
            LEFT.store(left.wrapping_sub(1), Relaxed);
            if left == 0 { return std::ptr::null_mut(); }
        }
        LIVE.fetch_add(1, Relaxed);
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, address: *mut u8, layout: Layout) {
        LIVE.fetch_sub(1, Relaxed);
        unsafe { System.dealloc(address, layout) }
    }
}
unsafe extern "C" { fn prctl(option: i32, value: u64) -> i32; }
#[global_allocator]
static ALLOCATOR: Refusing = Refusing;

/// One run after a first one, which decodes the layout for good.
fn run(allowed: usize) -> (u32, i64, u64) {
    let (mut out, mut failure) = ([71], [0; 4]);
    assert_eq!(invoke(20, &mut out, &mut failure), 0);
    let expected = out[0];
    let live = LIVE.load(Relaxed);
    LEFT.store(allowed, Relaxed);
    out = [71];
    let status = invoke(20, &mut out, &mut failure);
    LEFT.store(usize::MAX, Relaxed);
    assert_eq!(LIVE.load(Relaxed), live, "after {allowed}");
    assert_eq!(out[0], if status == 0 { expected } else { 71 });
    (status, out[0] as i64, failure[0])
}

fn main() {
    // Memory that the JSON reader or a text needs ends the process when it is
    // refused, as in `run`. So each refusal has a process of its own.
    if let Ok(allowed) = std::env::var("ALLOWED") {
        // No core dumps, which take longer than the runs.
        assert_eq!(unsafe { prctl(4, 0) }, 0);
        let (status, _, site) = run(allowed.parse().unwrap());
        println!("{status} {site}");
        return;
    }
    let (_, result, _) = run(usize::MAX);
    println!("result {result}");
    let program = std::env::current_exe().unwrap();
    for allowed in 0.. {
        let mut one = std::process::Command::new(&program);
        let one = one.env("ALLOWED", allowed.to_string()).output().unwrap();
        let error = String::from_utf8(one.stderr).unwrap();
        if one.status.success() {
            let outcome = String::from_utf8(one.stdout).unwrap();
            if outcome.starts_with("0 ") { break; }
            println!("site {}", outcome.trim().strip_prefix("1 ").unwrap());
        } else {
            assert!(error.starts_with("memory allocation of "), "{allowed}: {error}");
            println!("abort");
        }
    }
}"#;

/// The modules of the runtime that the codecs need.
fn modules() -> String {
    let runtime = Path::new(env!("CARGO_MANIFEST_DIR")).join("runtime/native_cpu");
    let module = |name: &str, file: &str| {
        let path = runtime.join(file);
        format!("#[path={path:?}] mod {name};\n")
    };
    // The launcher's own `known_layout` also needs the whole launcher.
    [
        module("wire", "launcher_wire.rs"),
        module("flat_wire", "launcher_flat_wire.rs"),
        module("schema_v1", "schema_v1.rs"),
        module("sorted_v1", "sorted_v1.rs"),
        r#"mod flat {
    use super::flat_wire::{Kind, Value};
    use std::cell::RefCell;
    /// It needs serde, which is not here.
    pub(super) fn serde_text(_: Kind, _: [u64; 2]) -> Option<String> { None }
    pub(super) fn known_layout(text: &str) -> Option<&'static Value<'static>> {
        thread_local! {
            static KNOWN: RefCell<Vec<(String, &'static Value<'static>)>> = const { RefCell::new(Vec::new()) };
        }
        KNOWN.with_borrow_mut(|known| {
            if let Some((_, layout)) = known.iter().find(|(name, _)| name == text) {
                return Some(*layout);
            }
            let layout = Value::read(Value::text_bytes(text)?.leak())?;
            known.push((text.into(), Box::leak(Box::new(layout))));
            Some(known.last()?.1)
        })
    }
}
"#
        .into(),
    ]
    .concat()
}

/// The result of a program, the operations that report a refused allocation,
/// and how many refusals end the process instead.
fn refusals(body: &str) -> (i64, BTreeSet<String>, usize) {
    let (printed, sites) = fixture_with(&modules(), body, MAIN, &[], |module| {
        let sites = module.failure_sites.iter();
        sites
            .map(|site| (site.class, site.operation.to_string()))
            .collect::<Vec<_>>()
    });
    let mut lines = printed.lines();
    let result = lines.next().unwrap().strip_prefix("result ").unwrap();
    let mut refused = BTreeSet::new();
    let mut aborted = 0;
    for line in lines {
        let Some(site) = line.strip_prefix("site ") else {
            aborted += 1;
            continue;
        };
        let (class, operation) = &sites[site.parse::<usize>().unwrap()];
        assert_eq!(*class, crate::FailureClass::HostAbort, "{operation}");
        refused.insert(operation.clone());
    }
    (result.parse().unwrap(), refused, aborted)
}

#[test]
fn refused_codecs_release_what_they_hold() {
    let (result, refused, aborted) = refusals(BODY);
    // One row that comes back, and two errors.
    let errors = ["missing field 'y'", "expected codec version 3"].map(|e| 1000 * e.len());
    let expected = 23 + "a text 20".len() + "a longer text on the heap".len();
    assert_eq!(result, (expected + errors.iter().sum::<usize>()) as i64);
    for operation in [
        "schemaIngest",
        "schemaParse",
        "schemaPrint",
        "schemaWireVersion",
    ] {
        assert!(refused.contains(operation), "{refused:?}");
    }
    assert!(aborted > 0, "the JSON reader allocates");
}

#[test]
fn refused_sorted_json_releases_what_it_holds() {
    let (result, refused, _) = refusals(
        r#"use std.collections as c
texts(i, n) : Int × Int → Seq String ← [f"{i}", f"{n}"]
row(i, n) ← ((n - i, f"key {i}"), ⟨z: texts(i, n) ∥ a: Some(f"a longer text on the heap {i}") ∥ m: c.setFromItems([(i, true), (0, false)])⟩)
main(n) : Int → Int ← length(c.serializeSorted(c.mapFromEntries([row(1, n), row(2, n), row(3, n)])))
"#,
    );
    let row = |i: i64| {
        format!(
            r#"[[{},"key {i}"],{{"a":{{"some":"a longer text on the heap {i}"}},"m":[[0,false],[{i},true]],"z":["{i}","20"]}}]"#,
            20 - i
        )
    };
    let expected = format!("[{},{},{}]", row(3), row(2), row(1));
    assert_eq!(result, expected.len() as i64);
    assert!(refused.contains("serializeSorted"), "{refused:?}");
}

/// A conditional lends a slice of a text that later steps only read, and a codec
/// only reads. A copy would not change a result, so only the copied bytes show it.
#[test]
fn codecs_do_not_copy_their_documents() {
    let main = r#"
fn main() {
    let (mut out, mut failure) = ([0], [0; 4]);
    let before = texts::copied() + bytes::traffic();
    assert_eq!(invoke(3, &mut out, &mut failure), 0);
    println!("{} {}", out[0], texts::copied() + bytes::traffic() - before);
}"#;
    let run = |read: &str| {
        let body = format!(
            r#"use std.schema
pub type Row ← ⟨x: Int⟩
  codec 1
size(r) : Result Row String → Int ←
  match r
    Ok(row) → row.x
    Err(error) → length(error)
main(n) : Int → Int ←
  all ← iterate(s ↦ f"{{s}}{{s}}", 12, f"{{n}} ")
  part ← if n > 2 then slice(0, 8000, all) else ""
  length(part) + {read}
"#
        );
        let (printed, ()) = fixture_with(&modules(), &body, main, &[], |_| ());
        let (result, copied) = printed.trim().split_once(' ').unwrap();
        [result, copied].map(|n| n.parse::<usize>().unwrap())
    };
    let error = "invalid or oversized schema JSON".len();
    let [result, least] = run("length(all)");
    assert_eq!(result, 8000 + (2 << 12));
    for codec in ["ingest", "parse"] {
        let [result, copied] = run(&format!("size(schema.{codec}(Row(), all))"));
        assert_eq!(result, 8000 + error);
        assert!(copied < least + 8000, "{codec}: {copied}, {least}");
    }
}
