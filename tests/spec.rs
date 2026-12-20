use tessera::{Specification::*, specification};
include!("support/contract.rs");

const PERM: &str = "ensures result permutation-of input";
const ASC: &str = "ensures result nondecreasing";

#[test]
fn standalone_headers_and_exit_status() {
    use std::{
        io::Write,
        process::{Command, Stdio},
    };
    for (source, ok, expected) in [
        (format!("{PERM}\n{ASC}"), true, "Complete:"),
        (
            contract!("../examples/specs/smallest-pair.tes").into(),
            false,
            "Ambiguous:",
        ),
        (
            format!("{PERM}\nensures result nonempty"),
            false,
            "No valid output for input []",
        ),
        (
            "requires input length = 1000".into(),
            false,
            "Inconclusive:",
        ),
    ] {
        let source = format!(
            "example(input)\n  spec\n    {}\n  ← ?",
            source.trim().replace('\n', "\n    ")
        );
        let mut child = Command::new(env!("CARGO_BIN_EXE_tessera"))
            .args(["spec", "-"])
            .env("TESSERA_LEAN", "/missing")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(source.as_bytes())
            .unwrap();
        let out = child.wait_with_output().unwrap();
        assert_eq!(out.status.success(), ok);
        let text = String::from_utf8(out.stdout).unwrap();
        assert!(text.contains(expected) && !text.contains('\x1b'), "{text}");
    }
}

#[test]
fn declarations_are_independent_of_implementation() {
    let header = format!("{PERM}\n{ASC}");
    for suffix in [
        "",
        "\nf(x) ← x",
        "\nf(x) ← x → positive",
        "\nf(x) ← x → take 0 → take 1",
    ] {
        assert!(matches!(
            specification(&format!("{header}{suffix}")).unwrap(),
            Complete(_)
        ));
        assert_eq!(
            specification(&format!("{PERM}{suffix}")).unwrap(),
            Ambiguous {
                input: vec![0, 1],
                first: vec![0, 1],
                second: vec![1, 0]
            }
        );
    }
    for body in ["f ← sum", "f(x) ← x / length(x)", "f(x) ← ⟨a:x ∥ b:x⟩", ""] {
        assert!(specification(body).is_err());
    }
}

#[test]
fn existence_and_uniqueness_are_separate() {
    for source in [
        "ensures result submultiset-of input\nensures result length = input\nensures result nonincreasing",
        "requires input distinct\nensures result permutation-of input\nensures result distinct\nensures result nondecreasing",
        "ensures result length = 0",
        "requires input length = 1\nensures result permutation-of input",
    ] {
        assert!(
            matches!(specification(source).unwrap(), Complete(_)),
            "{source}"
        );
    }
    for extra in ["positive", "distinct", "nonempty", "nonincreasing"] {
        let source = format!("{PERM}\n{ASC}\nensures result {extra}");
        assert!(
            matches!(specification(&source).unwrap(), NoOutput { .. }),
            "{source}"
        );
    }
    assert!(
        specification("requires input nonempty\nrequires input length = 0")
            .unwrap_err()
            .contains("Empty input domain")
    );
    assert!(matches!(
        specification(&format!("requires input length = 500\n{PERM}")).unwrap(),
        Inconclusive { tested: 0 }
    ));
    assert!(matches!(
        specification("ensures result length = 500").unwrap(),
        Inconclusive { tested: 1.. }
    ));
    let source = "requires input length = 8\nensures result length = 3\nensures result nondecreasing\nensures result submultiset-of input";
    assert!(matches!(specification(source).unwrap(), Ambiguous { .. }));
}
