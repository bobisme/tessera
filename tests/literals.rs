use tessera::language::Language;
use tessera::source::{Kind, TextLiteral, TextPart, lower_text, scan};

#[test]
fn text_literals_decode_with_original_spans() {
    let src = concat!(
        "μ ← \"x#y\\n\" # comment\r\n",
        "r ← '\\u{3bb}'\r\n",
        "s ← f\"{{#}} \\u{7b} {café.price} \\\"!\\\"\"\r\n",
        "b ←\r\n",
        "  \"\"\"\r\n",
        "    # \\n\r\n",
        "\r\n",
        "  end  \r\n",
        "  \"\"\"\r\n",
    );
    let scanned = scan(src);
    assert!(scanned.problems.is_empty(), "{:?}", scanned.problems);
    let values: Vec<_> = scanned
        .tokens
        .iter()
        .filter(|token| matches!(token.kind, Kind::Text | Kind::Rune))
        .map(|token| lower_text(src, token).unwrap())
        .collect();
    let path = src.find("café.price").unwrap();
    assert_eq!(
        values,
        [
            TextLiteral::Plain("x#y\n".into()),
            TextLiteral::Rune('λ'),
            TextLiteral::Interpolated(vec![
                TextPart::Text("{#} { ".into()),
                TextPart::Expression(path..path + "café.price".len()),
                TextPart::Text(" \"!\"".into()),
            ]),
            TextLiteral::Plain("  # \\n\r\n\r\nend  \r\n".into()),
        ]
    );
}

#[test]
fn malformed_literals_keep_later_declarations() {
    for (literal, at, message) in [
        ("\"missing", "\"", "unterminated string"),
        ("'\\u{+31}'", "\\", "Unicode scalar"),
        ("'\\u{110000}'", "\\", "Unicode scalar"),
        ("'\\u{d800}'", "\\", "Unicode scalar"),
        ("f\"{x # comment}\"", "#", "comment"),
        ("f\"{ }\"", "{", "needs an expression"),
        ("f\"{x:.2}\"", ":", "no format"),
        ("f\"{x y z}\"", "z", "expected '}'"),
        ("f\"{x\"", "{", "unclosed interpolation"),
        ("f\"x}\"", "}", "unmatched"),
        ("1e+_2", "_", "underscores"),
        ("1._2", "_", "underscores"),
        ("123_", "_", "underscores"),
        ("0xff_", "_", "underscores"),
        ("0x_1", "_", "underscores"),
        ("0x12z", "z", "after a number"),
        ("1e+", "1", "exponent"),
    ] {
        let src = format!("μ ← {literal}\r\nnext ← 42\r\n");
        let tree = tessera::syntax_tree::parse(&src, Language::Today);
        let offset = src.find(at).unwrap();
        assert!(
            tree.problems
                .iter()
                .any(|p| p.at == offset && p.column == offset && p.message.contains(message)),
            "{literal}: {:?}",
            tree.problems
        );
        assert_eq!(
            tree.text(*tree.nodes[tree.root].children.last().unwrap()),
            "next ← 42"
        );
    }

    for (src, line, message) in [
        (
            "μ ←\r\n  \"\"\"\r\n bad\r\n  \"\"\"\r\nnext ← 1\r\n",
            2,
            "underindented",
        ),
        (
            "μ ←\n  \"\"\"\n  never closed\nnext ← 1\n",
            1,
            "unterminated",
        ),
        ("μ ← \"\"\"wrong\nnext ← 1\n", 0, "own line"),
    ] {
        let tree = tessera::syntax_tree::parse(src, Language::Today);
        assert!(
            tree.problems
                .iter()
                .any(|p| p.line == line && p.message.contains(message)),
            "{:?}",
            tree.problems
        );
        assert_eq!(
            tree.text(*tree.nodes[tree.root].children.last().unwrap()),
            "next ← 1"
        );
    }
}

#[test]
fn formatter_keeps_quoted_literals_and_numeric_boundaries() {
    let src = "μ←\"a  # {b}\\n\" # note\nr←'\\u{3bb}'\nf←f\"{{#}} {x.y}\"\nn←0x1e+1.5e-3\n";
    let formatted = tessera::format::format(src, Language::Today).unwrap();
    assert_eq!(
        formatted,
        "μ ← \"a  # {b}\\n\"  # note\nr ← '\\u{3bb}'\nf ← f\"{{#}} {x.y}\"\nn ← 0x1e + 1.5e-3\n"
    );
    assert_eq!(
        tessera::format::format(&formatted, Language::Today).unwrap(),
        formatted
    );
    let before = tessera::syntax_tree::parse(src, Language::Today);
    assert!(before.equivalent(&tessera::syntax_tree::parse(&formatted, Language::Today)));
}

#[test]
fn numeric_literals_lower_through_execution_frontends() {
    let graph = tessera::parse("f(xs) ← xs → sort → take(0x0_2)").unwrap();
    assert_eq!(graph.run(vec![3, 1, 2], false).unwrap(), "⟨result: [1, 2]⟩");
    let program = |expr: &str| {
        tessera::composite::Program::parse(&format!("f : Vec F64 0x0_2 → F64\nf(x) ← {expr}"))
    };
    let plan = program("sum x + 0x0_2 + 1_0e-1").unwrap();
    assert_eq!(plan.reference_real(&[1.0, 2.0], "").unwrap(), "⟨result: 6⟩");
    let plan = program("-0x8000_0000_0000_0000").unwrap();
    assert!(plan.reference_real(&[1.0, 2.0], "").is_ok());
    assert!(
        program("0x8000_0000_0000_0000")
            .err()
            .unwrap()
            .contains("integer literal out of range")
    );
    assert!(
        program("-9_223_372_036_854_775_809")
            .err()
            .unwrap()
            .contains("integer literal out of range")
    );
    assert!(
        program("1e309")
            .err()
            .unwrap()
            .contains("F64 literal out of range")
    );
    let plan = tessera::composite::Program::parse(
        "f : Vec Int[-0x8000_0000_0000_0000..0x7f] n → Int\nf(x) ← sum x",
    )
    .unwrap();
    assert!(plan.reference(&[i64::MIN]).is_ok());
    assert!(plan.reference(&[128]).is_err());
}

#[test]
fn numeric_evaluation_rejects_unavailable_interpolation_disclosure() {
    for error in [
        tessera::parse("f(xs) ← f\"{xs.price}\"").err().unwrap(),
        tessera::composite::Program::parse("f(xs) ← f\"{xs.price}\"")
            .err()
            .unwrap(),
        tessera::indexed::Program::parse("f(xs) ← f\"{xs.price}\"")
            .err()
            .unwrap(),
    ] {
        assert!(
            error.contains("disclosure rights are unavailable"),
            "{error}"
        );
    }
}
