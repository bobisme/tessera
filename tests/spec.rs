use tessera::{Specification::*, specification};

const PERM: &str = "ensures result permutation-of input";
const ASC: &str = "ensures result nondecreasing";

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
