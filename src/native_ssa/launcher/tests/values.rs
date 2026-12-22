//! Nested layouts of variants, Result and Option at either side of the entry.
use super::*;
use crate::native_ssa::launcher::flat::metadata::{Case, Kind, Metadata, Output, Value};

const SOURCE: &str = "type T ← Text(String) | Both(String, Int) | Hollow\nmain(o, n) : Option (Result Int String) × Int[1..3] → Result (T, Seq Int) String ← match o\n  Some(Ok(x)) → Ok((Both(\"é\", x), [x, n]))\n  Some(Err(s)) → Err(s)\n  None → Ok((Hollow(), []))\n";

fn launcher<T>(
    root: &Path,
    source: &str,
    consume: impl FnOnce(crate::native_ssa::FunctionId, Launcher) -> T,
) -> T {
    let entry = root.join("main.tes");
    fs::write(&entry, source).unwrap();
    let linked = Project::load(entry).unwrap().link().unwrap();
    linked
        .with_native_ssa_launcher(|_, entry, launcher| consume(entry, launcher))
        .unwrap()
}

#[test]
fn nested_layouts_are_strict_metadata_with_their_own_feature() {
    let dir = tempfile::tempdir().unwrap();
    let bytes = launcher(dir.path(), SOURCE, |_, launcher| {
        assert!(launcher.uses_flat_values());
        launcher.bytes
    });
    let decoded = Metadata::decode(&bytes).unwrap();
    let int = || Value::Leaf(Kind::Scalar(wire::Kind::I64));
    let string = || Value::Leaf(Kind::STRING);
    let case = |name: &'static str, fields| Case {
        name: name.into(),
        opaque: false,
        fields,
    };
    let variant = Value::Variant(vec![
        case("Text", vec![string()]),
        case("Both", vec![string(), int()]),
        case("Hollow", vec![]),
    ]);
    let ok = Value::Tuple(vec![variant, Value::Leaf(Kind::Sequence)]);
    let result = Value::Result([ok, string()].into());
    assert_eq!(decoded.result, Output::Main(result));
    assert_eq!(decoded.result.words(), 1 + (1 + 2 + 3) + 2 + 2);
    assert!(decoded.needs_values());
    assert_eq!(decoded.params.len(), 2);
    assert_eq!(decoded.params[0].words(), 5);
    for end in 0..bytes.len() {
        assert!(Metadata::decode(&bytes[..end]).is_none(), "prefix {end}");
    }
    assert!(Metadata::decode(&[&bytes[..], &[0]].concat()).is_none());

    // The result layout follows the header and one tag for each parameter.
    let mut layout = Vec::new();
    decoded.result.encode_layout(&mut layout);
    let at = 8 + 4 + 4 + 1 + decoded.params.len();
    assert_eq!(bytes[at..at + layout.len()], layout);
    let accepted = |layout_now: &[u8]| {
        let rest = &bytes[at + layout.len()..];
        Metadata::decode(&[&bytes[..at], layout_now, rest].concat()).is_some()
    };
    let int = Kind::Scalar(wire::Kind::I64).tag();
    // Unit, Option, Result: 22, 12, 26. General layouts start with 21.
    assert!(accepted(&[2, 21, 26, int, 22]));
    assert!(accepted(&[0, 21, 26, int, 22]));
    let nested = |depth: usize| [vec![0, 21], vec![12; depth], vec![22]].concat();
    assert!(accepted(&nested(80)));
    for (why, malformed) in [
        (
            "an Err of a value that is not a Result",
            vec![2, 21, 12, 22],
        ),
        ("a missing marker", vec![0, 26, int, 22]),
        (
            "a marker on an older layout",
            vec![0, 21, 13, 1, 0, 0, 0, int],
        ),
        ("a repeated marker", vec![0, 21, 12, 21, 22]),
        ("an unknown tag", vec![0, 21, 29]),
        ("a case that is neither open nor opaque", {
            let mut variant = vec![0, 21, 27, 1, 0, 0, 0, 1, 0, 0, 0, b'A', 2];
            variant.extend([0; 4]);
            variant
        }),
        ("a layout deeper than the decoder reads", nested(81)),
        ("more nodes than the decoder reads", {
            let mut wide = vec![0, 21, 13];
            wide.extend(4096_u32.to_le_bytes());
            wide.extend([22; 4096]);
            wide
        }),
    ] {
        assert!(!accepted(&malformed), "{why}");
    }
}

/// A trusted kernel never returns these words. The launcher refuses to publish
/// them, and frees each owner that it was given at most once.
#[test]
fn malformed_variants_publish_nothing_and_release_once() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let source = SOURCE.replacen(
        "Option (Result Int String) × Int[1..3]",
        "Option Int × Int",
        1,
    );
    let source = source
        .replace("Some(Ok(x))", "Some(x)")
        .replace("  Some(Err(s)) → Err(s)\n", "")
        .replace("  None → Ok((Hollow(), []))", "  None → Err(\"none\")");
    let (metadata, id) = launcher(root, &source, |entry, launcher| {
        (launcher.object().unwrap(), entry.0)
    });
    fs::write(root.join("metadata.o"), metadata).unwrap();
    // Lanes: Result tag, T tag, Text(ptr, n), Both(ptr, n, Int), Seq Int, Err.
    fs::write(
        root.join("kernel.c"),
        format!(
            r#"
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
static void *owners[2];
static int freed[2];
void __real_free(void *);
void __wrap_free(void *p) {{
    for (int i = 0; i < 2; i++) if (p && p == owners[i]) freed[i]++;
    __real_free(p);
}}
__attribute__((destructor)) static void report(void) {{
    fprintf(stderr, "freed %d%d\n", freed[0], freed[1]);
}}
int tessera_fn_{id}(const uint64_t *args, uint64_t *out, uint64_t *failure) {{
    int64_t *owner = malloc(24), *items = owner + 1;
    owner[0] = 2; items[0] = 4; items[1] = -5;
    owners[0] = strdup("k"); owners[1] = owner;
    memset(out, 0, 11 * sizeof *out);
    out[1] = 1; out[4] = (uint64_t)owners[0]; out[5] = 1; out[6] = 9;
    out[7] = (uint64_t)items; out[8] = 2;
    switch (args[2]) {{
    case 1: out[0] = 2; break;                                // unknown Result case
    case 2: out[1] = 3; break;                                // unknown variant case
    case 3: out[1] = UINT64_MAX; break;
    case 4: out[1] = 0; break;                                // payload of another case
    case 5: out[1] = 2; break;                                // payload under Hollow
    case 6: out[2] = out[4]; out[3] = 1; break;               // one owner, two cases
    case 7: out[9] = out[4]; out[10] = 1; out[4] = out[5] = 0; break; // Err text under Ok
    case 8: out[0] = 1; break;                                // Ok lanes under Err
    }}
    return 0;
}}
"#
        ),
    )
    .unwrap();
    let archive = distribution_launcher(root);
    let executable = root.join("app");
    checked(
        Command::new("cc")
            .current_dir(root)
            .args(["-Wl,--wrap=free", "kernel.c", "metadata.o"])
            .arg(&archive)
            .arg("-o")
            .arg(&executable),
    );
    for mode in 0..=8 {
        let input = format!("[null,{mode}]");
        let output = invoke(&mut Command::new(&executable), input.as_bytes());
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.ends_with("freed 11\n"), "{mode}: {stderr}");
        if mode == 0 {
            assert_eq!(stdout, "⟨result: Ok((Both(\"k\", 9), [4, -5]))⟩\n");
            assert_eq!(output.status.code(), Some(0));
        } else {
            assert_eq!((output.status.code(), &*stdout), (Some(1), ""), "{mode}");
            assert!(
                stderr.contains("invalid flat collection result"),
                "{mode}: {stderr}"
            );
        }
    }
}
