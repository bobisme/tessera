use super::*;
use crate::native_ssa::launcher::flat::metadata::{Kind, Metadata, Output, Value};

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
            ("a", Value::Option(Kind::Sequence)),
            ("n", Value::Leaf(int)),
            ("p", Value::Tuple(vec![Kind::Sequence, bool])),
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
    for (why, malformed) in [
        ("unknown form", vec![2, sequence]),
        ("no fields", record(&[])),
        ("too many fields", record(&many)),
        ("empty name", record(&[("", &[sequence])])),
        ("duplicate name", record(&[("a", &[1]), ("a", &[1])])),
        ("unknown leaf", record(&[("a", &[99])])),
        ("zero leaf", record(&[("a", &[0])])),
        ("text leaf", record(&[("a", &[Kind::STRING.tag()])])),
        ("tagged leaf", record(&[("a", &[Kind::OptionalInt.tag()])])),
        ("nested layout tag", record(&[("a", &[11])])),
        ("nested option", record(&[("a", &[12, 12, 1])])),
        ("text option", record(&[("a", &[12, Kind::STRING.tag()])])),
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

/// A trusted kernel never returns these words. The launcher still refuses to
/// publish them, and frees each span it was given at most once.
#[test]
fn malformed_kernel_results_publish_nothing_and_release_once() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let source = "main(k) : Int → ⟨a: Option (Seq Int) ∥ m: Map Int Int ∥ b: Seq Int⟩ ←\n  xs ← [k, k + 1]\n  ⟨a: if k > 0 then Some(xs) else None() ∥ m: frequencies(xs) ∥ b: xs⟩\n";
    let entry = root.join("main.tes");
    fs::write(&entry, source).unwrap();
    let linked = Project::load(entry).unwrap().link().unwrap();
    let (assembly, id) = linked
        .with_native_ssa_launcher(|_, entry, launcher| (launcher.assembly(), entry.0))
        .unwrap();
    fs::write(root.join("metadata.s"), assembly).unwrap();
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
    int64_t *p = calloc(n, 8);
    for (int j = 0; j < n; j++) p[j] = j + 1;
    spans[i] = p;
    return (uint64_t)p;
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
    case 4: out[4] = 1; break;                    // half a map entry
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
            .args(["-Wl,--wrap=free", "kernel.c", "metadata.s"])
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
            "⟨a: Some([1, 2]), m: Map [(1, 2)], b: [1]⟩\n".into(),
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
