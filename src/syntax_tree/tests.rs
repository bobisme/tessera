use super::*;

fn clean(source: &str) -> Tree<'_> {
    let tree = parse(source);
    assert!(tree.problems.is_empty(), "{:?}", tree.problems);
    tree
}

fn shape(tree: &Tree<'_>, id: NodeId) -> String {
    let node = &tree.nodes[id];
    if node.children.is_empty() {
        return tree.text(id).to_owned();
    }
    let children: Vec<_> = node.children.iter().map(|&id| shape(tree, id)).collect();
    format!("({:?} {})", node.kind, children.join(" "))
}

#[test]
fn precedence_and_associativity() {
    let tree = clean("f ← -sum xs[i].value² + b × c - d ≤ e <= g && ok ∨ bad → sqrt → out");
    let expected = concat!(
        "(File (Definition f ← (Suite ",
        "(Pipeline (Pipeline (Or (And ",
        "(Compare (Add (Add (Negate - (Apply sum (Square (Access (Index xs (List [ i ])) . value) ²))) ",
        "+ (Multiply b × c)) - d) ≤ e <= g) && ok) ∨ bad) → sqrt) → out))))"
    );
    assert_eq!(shape(&tree, tree.root), expected);
}

/// As in the compiler, a field, an index or a call may follow `?` (bn-2eni1).
#[test]
fn propagation_is_a_postfix_like_the_others() {
    let tree = clean("f ← Ok(a(n)?.b? + a(n)?.1 + a(n)?[0]²)\n");
    assert_eq!(
        shape(&tree, tree.root),
        concat!(
            "(File (Definition f ← (Suite (Call Ok (List ( (Add (Add ",
            "(Propagate (Access (Propagate (Call a (List ( n ))) ?) . b) ?) + ",
            "(Access (Propagate (Call a (List ( n ))) ?) . 1)) + ",
            "(Square (Index (Propagate (Call a (List ( n ))) ?) (List [ 0 ])) ²)) ))))))"
        )
    );
}

#[test]
fn lambda_call_propagation_hole_and_wildcard_are_distinct() {
    let tree = clean("f ← map((x,y) ↦ readText(x)? + y², _)\ng ← ?\nh ←\n  ?\n");
    assert_eq!(
        shape(&tree, tree.root),
        concat!(
            "(File (Definition f ← (Suite (Call map (List ( ",
            "(Lambda (Parameters ( x , y )) ↦ (Add (Propagate (Call readText (List ( x ))) ?) + (Square y ²)))",
            " , _ ))))) (Definition g ← (Suite ?)) (Definition h ← (Suite ?)))"
        )
    );
    let kinds = |kind| tree.nodes.iter().filter(|n| n.kind == kind).count();
    assert_eq!(kinds(NodeKind::Hole), 2);
    assert_eq!(kinds(NodeKind::Wildcard), 1);
    assert_eq!(kinds(NodeKind::Propagate), 1);
    assert!(!parse("f ← f x y").problems.is_empty());
    assert!(!parse("f ← ? + 1").problems.is_empty());
}

#[test]
fn header_and_nested_suites_with_continuations() {
    let tree = clean(concat!(
        "## Projection.\r\n",
        "# more detail\r\n",
        "pub project(w, xs)\r\n",
        "  : Matrix F32 k n\r\n",
        "  × Matrix F32 m k\r\n",
        "  → Matrix F32 m n\r\n",
        "  effects\r\n",
        "    read\r\n",
        "  spec\r\n",
        "    requires k > 0\r\n",
        "  ←\r\n",
        "    result ←\r\n",
        "      mul(xs,\r\n",
        "  # comments and blank lines don't set the suite indent\r\n",
        "\r\n",
        "w)\r\n",
        "        → normalize\r\n",
        "    result → finish\r\n",
        "next ← 0\r\n",
    ));
    let items = &tree.nodes[tree.root].children;
    assert_eq!(tree.documentation, vec![(items[0], 0)]);
    assert_eq!(tree.nodes[tree.root].children.len(), 2);
    let project = shape(&tree, items[0]);
    assert!(project.contains("(Signature : (TypeFunction (TypeProduct (TypeApply Matrix F32 k n) × (TypeApply Matrix F32 m k)) → (TypeApply Matrix F32 m n)))"), "{project}");
    assert!(
        project.contains("(Effects effects (Clause read)) (Spec spec (Clause requires k > 0))"),
        "{project}"
    );
    assert!(project.contains("(Suite (Binding result ← (Suite (Pipeline (Call mul (List ( xs , w ))) → normalize))) (Pipeline result → finish))"), "{project}");
}

#[test]
fn types_have_their_own_operator_nodes() {
    let tree = clean("f(x) : Int[-12..12] × Array F32 [b,t,d] → (Int → Int) ← x");
    let file = shape(&tree, tree.root);
    assert!(file.contains("(TypeRange (Negate - 12) .. 12)"), "{file}");
    assert!(file.contains("(TypeFunction (TypeProduct"), "{file}");
    assert!(
        file.contains("(Group ( (TypeFunction Int → Int) ))"),
        "{file}"
    );
    assert!(
        parse("f(x) : Int? ← x")
            .problems
            .iter()
            .any(|p| p.message.contains("signature"))
    );
}

#[test]
fn glyphs_literals_and_equivalence() {
    let compact = clean("solve ← ⟨most: ∏↑3⍖ ∥ least: ∏↑3⍏⟩⊕⧻");
    let spaced = clean("solve ← ⟨ most: ∏ ↑ 3 ⍖ ∥ least: ∏ ↑ 3 ⍏ ⟩ ⊕ ⧻\n");
    assert!(compact.equivalent(&spaced));
    assert_eq!(
        compact
            .nodes
            .iter()
            .filter(|n| n.kind == NodeKind::GlyphStage)
            .count(),
        7
    );
    let tree = clean("μ ← \"a#b\" # comment\r\nr ← 'λ'\r\n");
    let literal = tree
        .nodes
        .iter()
        .find(|n| n.kind == NodeKind::Text)
        .unwrap();
    assert_eq!(&tree.source[literal.span.clone()], "\"a#b\"");
    assert_eq!(literal.span, 7..12);
    assert_eq!(tree.trivia[0].span.start, 13);
    assert!(tree.equivalent(&clean("μ←\"a#b\"\nr ← 'λ'")));
    assert!(!tree.equivalent(&clean("μ←\"ab\"\nr ← 'λ'")));
}

#[test]
fn adjacent_definitions_survive_errors_at_exact_byte_columns() {
    let source = concat!(
        "## Detached.\r\n\r\n",
        "pub broken(x)\r\n",
        "  : Int → Int\r\n",
        "  spec\r\n",
        "    requires x > 0\r\n",
        "   ← x\r\n",
        "λ ← \"oops\r\n",
        "brackets ← apply([1,\r\n",
        "next() : Int ← 42\r\n",
        "tabbed ←\r\n",
        "\t1\r\n",
        "bad(x) ←\r\n",
        "  requires x > 0\r\n",
        "  y ←\r\n",
        "      x\r\n",
        "    y\r\n",
        "  x\r\n",
        "last ← ?\r\n",
    );
    let tree = parse(source);
    let problem = |line, column, message: &str| {
        assert!(
            tree.problems
                .iter()
                .any(|p| (p.line, p.column) == (line, column) && p.message.contains(message)),
            "{:?}",
            tree.problems
        );
    };
    problem(0, 0, "documentation");
    problem(6, 3, "column 3");
    problem(7, 7, "unterminated string");
    problem(8, 22, "expected an expression");
    problem(11, 0, "tabs");
    problem(13, 2, "inside a 'spec'");
    problem(16, 4, "column 3");
    let items = &tree.nodes[tree.root].children;
    assert_eq!(items.len(), 7);
    assert_eq!(tree.text(items[3]), "next() : Int ← 42");
    assert_eq!(tree.text(items[6]), "last ← ?");
}

#[test]
fn deep_syntax_is_diagnosed_and_the_next_definition_survives() {
    let source = format!("f ← {}0{}\nnext ← 1", "(".repeat(300), ")".repeat(300));
    let tree = parse(&source);
    assert_eq!(tree.problems.len(), 1);
    assert!(tree.problems[0].message.contains("nesting"));
    let items = &tree.nodes[tree.root].children;
    assert_eq!(tree.text(items[1]), "next ← 1");
}

#[test]
fn axis_labels_and_dimension_products_parse() {
    for source in [
        "trace(x) : Matrix F64 n n → F64 ← einsum[ii→](x)\n",
        "f(x, w) ← einsum[ij,j→i](x, w)\n",
        "f(x) : Matrix Int batch*context 2 → Array Int [batch,context,2] ← x → reshape [batch,_,2]\n",
    ] {
        let tree = parse(source);
        assert!(tree.problems.is_empty(), "{source}: {:?}", tree.problems);
        assert_eq!(crate::format::format(source).unwrap(), source);
    }
}

#[test]
fn if_arms_are_expressions_or_suites() {
    let tree = clean(concat!(
        "f(x) ←\n",
        "  if x then\n",
        "    a ← 1\n",
        "    a\n",
        "  else if y then 2\n",
        "  else z\n",
        "    → g\n",
    ));
    assert_eq!(
        shape(&tree, tree.root),
        concat!(
            "(File (Definition f (Parameters ( x )) ← (Suite ",
            "(If if x then (Suite (Binding a ← 1) a) else ",
            "(If if y then 2 else (Pipeline z → g))))))"
        )
    );
    // Each names the line at fault once.
    for (source, line) in [
        ("f(x) ←\n  if x then 1\n  2\n", 1),
        ("f(x) ←\n  if x then\n    a ← 1\n    a\n  b\n", 3),
        ("f(x) ←\n  if x then 1\n  else\n  2\n", 2),
        ("f(x) ← if x then 1\n  else 2\n  3\n", 2),
    ] {
        let problems = parse(source).problems;
        assert_eq!(
            problems.first().map(|p| p.line),
            Some(line),
            "{source}{problems:?}"
        );
    }
}

#[test]
fn ranges_and_spreads_are_nodes() {
    let tree = clean("f(xs, n) ←\n  0..<n + 1 → g\n    → h");
    let shape_of = |tree: &Tree<'_>| shape(tree, tree.root);
    let text = shape_of(&tree);
    assert!(text.contains("(Range 0 ..< (Add n + 1))"), "{text}");
    let tree = clean("f(xs, n) ← [1, ..xs, ..-1..=n]");
    let text = shape_of(&tree);
    assert!(text.contains("(Spread .. xs)"), "{text}");
    assert!(
        text.contains("(Spread .. (Range (Negate - 1) ..= n))"),
        "{text}"
    );
    // An operator at the end or the start of a line joins two lines.
    let one = shape_of(&clean("f(n) ←\n  x ← 0..<n + 1\n  x"));
    for lines in [
        "f(n) ←\n  x ← 0..<n +\n    1\n  x",
        "f(n) ←\n  x ← 0\n    ..<n\n    + 1\n  x",
    ] {
        assert_eq!(shape_of(&clean(lines)), one);
    }
}
