use super::*;

fn parse(text: &str) -> Tree<'_> {
    super::parse(text, Language::Today)
}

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

// rewrite:keep, this is about the text itself.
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
        project.contains(
            "(Effects effects (Clause read)) (Spec spec (Clause requires (Compare k > 0)))"
        ),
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
fn literals_and_equivalence() {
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
        "trace(x: Matrix F64 n n) → F64 ← einsum[ii→](x)\n",
        "f(x, w) ← einsum[ij,j→i](x, w)\n",
        "f(x: Matrix Int batch*context 2) → Array Int [batch,context,2] ← x → reshape([batch,_,2])\n",
    ] {
        let tree = parse(source);
        assert!(tree.problems.is_empty(), "{source}: {:?}", tree.problems);
        assert_eq!(
            crate::format::format(source, Language::Today).unwrap(),
            source
        );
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

/// The shape of one part of a program without its tokens.
fn part(source: &str, kind: NodeKind) -> String {
    let tree = clean(source);
    let id = tree.nodes.iter().position(|node| node.kind == kind);
    shape(
        &tree,
        id.unwrap_or_else(|| panic!("no {kind:?} in {source}")),
    )
}

#[test]
fn types_inside_a_body_are_beside_what_has_them() {
    assert_eq!(
        part(
            "f(n) ←\n  add : Int → Int ← x ↦ x + n\n  add(1)\n",
            NodeKind::Binding
        ),
        "(Binding (TypedParameter add : (TypeFunction Int → Int)) ← (Lambda x ↦ (Add x + n)))"
    );
    assert_eq!(
        part(
            "f(xs) ←\n  (a, b): (Int, Seq Int) ← (1, xs)\n  a\n",
            NodeKind::Binding
        ),
        "(Binding (TypedParameter (Tuple ( a , b )) : (Tuple ( Int , (TypeApply Seq Int) ))) ← (Tuple ( 1 , xs )))"
    );
    assert_eq!(
        part(
            "f(xs) ← fold((t: Int, (a, b): (Int, Bool)) ↦ t + a, 0, xs)\n",
            NodeKind::Lambda
        ),
        "(Lambda (Parameters ( (TypedParameter t : Int) , (TypedParameter (Tuple ( a , b )) : (Tuple ( Int , Bool ))) )) ↦ (Add t + a))"
    );
    let source = "main(n: Int) → Bool ←\n  small(j: Int, k: Seq Int) → Bool ←\n    m ← j\n    m < n\n  small(3, [])\n";
    let tree = clean(source);
    let inner = tree
        .nodes
        .iter()
        .position(|node| node.kind == NodeKind::Definition);
    assert_eq!(
        shape(&tree, inner.unwrap()),
        "(Definition small (Parameters ( (TypedParameter j : Int) , (TypedParameter k : (TypeApply Seq Int)) )) (Signature → Bool) ← (Suite (Binding m ← j) (Compare m < n)))"
    );
    let names: Vec<_> = tree.bindings().map(|(_, names, _)| names.len()).collect();
    assert_eq!(names, [1]);
    // A call and a comparison are neither.
    clean("f(x) ←\n  g(x) = x\n");
}

// rewrite:keep, this is about the text itself.
#[test]
fn declarations_have_their_types_tests_and_clauses() {
    for (source, kind, expected) in [
        (
            "pub opaque type Tree[a] ←\n  | Leaf(Type a)\n  | Node(Seq Tree, Int[0..9])\n  | Empty\n  codec 2\n",
            NodeKind::Declaration,
            "(Declaration pub opaque type Tree (List [ a ]) ← (TypeCases | (TypeCase Leaf (Tuple ( (TypeApply Type a) ))) | (TypeCase Node (Tuple ( (TypeApply Seq Tree) , (TypeIndex Int (List [ (TypeRange 0 .. 9) ])) ))) | (TypeCase Empty)) codec 2)",
        ),
        (
            "type Metres ← Metres(F64)\n",
            NodeKind::TypeCases,
            "(TypeCases (TypeCase Metres (Tuple ( F64 ))))",
        ),
        (
            "type Pairs ← Seq (Int, Int)\n",
            NodeKind::TypeApply,
            "(TypeApply Seq (Tuple ( Int , Int )))",
        ),
        (
            "type Row ← ⟨\n  a: Int\n  b: Seq Int\n⟩\n",
            NodeKind::Record,
            "(Record ⟨ (Field a : Int) (Field b : (TypeApply Seq Int)) ⟩)",
        ),
        (
            "test add\n  \"two\": 1, sum xs ⇒ Ok(3)\n",
            NodeKind::TestRow,
            "(TestRow \"two\" : 1 , (Apply sum xs) ⇒ (Call Ok (List ( 3 ))))",
        ),
        (
            "test std.add\n  1, 2 ⇒ 3\n",
            NodeKind::Declaration,
            "(Declaration test std . add (TestRow 1 , 2 ⇒ 3))",
        ),
        (
            "test \"a\"\n  x: Int ← 1\n  assert x = 1\n",
            NodeKind::Suite,
            "(Suite (Binding (TypedParameter x : Int) ← 1) (Compare x = 1))",
        ),
        (
            "property \"p\"\n  for x: Int, xs: Seq Int\n    requires x > 0\n    assert x > 0\n",
            NodeKind::Declaration,
            "(Declaration property \"p\" (Generators for (TypedParameter x : Int) , (TypedParameter xs : (TypeApply Seq Int))) (Suite (Compare x > 0) (Compare x > 0)))",
        ),
        (
            "f(x: Int) → Int\n  spec\n    requires length x > 0\n    requires input length ≥ 3\n    ensures result nonempty\n    ensures a.b sum-of xs\n    ensures a - b\n  ← x\n",
            NodeKind::Spec,
            "(Spec spec (Clause requires (Compare (Apply length x) > 0)) (Clause requires input length ≥ 3) (Clause ensures result nonempty) (Clause ensures a . b sum - of xs) (Clause ensures (Add a - b)))",
        ),
        (
            "f(x) ← ⟨a: ∑i,j x[i] × x[j] + x[i] ∥ b: 1⟩\n",
            NodeKind::IndexedSum,
            "(IndexedSum ∑ i , j (Add (Multiply (Index x (List [ i ])) × (Index x (List [ j ]))) + (Index x (List [ i ]))))",
        ),
    ] {
        assert_eq!(part(source, kind), expected, "{source}");
    }
}

/// Their own parser reports it, so the tree keeps the tokens and says nothing.
#[test]
fn what_a_declaration_cannot_have_stays_a_row_of_tokens() {
    for (source, tokens) in [
        ("type T ← ⟨a: ⟩\n", 7),
        ("type T ← A(Int) B\n", 8),
        ("test f\n  1, ⇒ 3\n", 6),
        ("property \"p\"\n  x > 0\n", 5),
        ("test \"a\"\n  assert (x\n", 5),
        ("sim \"s\"\n  run main(1)\n", 7),
        ("use std.seq as seq\n", 6),
    ] {
        let tree = clean(source);
        let declaration = &tree.nodes[tree.nodes[tree.root].children[0]];
        assert_eq!(declaration.kind, NodeKind::Declaration);
        assert_eq!(declaration.children.len(), tokens, "{source}");
        let leaf = |&id: &NodeId| tree.nodes[id].children.is_empty();
        assert!(declaration.children.iter().all(leaf), "{source}");
    }
}

/// The library and the examples have no form that the tree cannot read.
#[test]
fn reads_every_part_of_the_library_and_the_examples() {
    let mut folders = vec![std::path::PathBuf::from("stdlib"), "examples".into()];
    let mut declarations = 0;
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path);
                continue;
            }
            if path.extension().is_none_or(|extension| extension != "tes") {
                continue;
            }
            let source = std::fs::read_to_string(&path).unwrap();
            let tree = parse(&source);
            assert!(tree.problems.is_empty(), "{path:?}: {:?}", tree.problems);
            for node in &tree.nodes {
                if node.kind != NodeKind::Declaration {
                    continue;
                }
                let word = |id: &NodeId| matches!(tree.text(*id), "use" | "sim");
                let read = |id: &NodeId| !tree.nodes[*id].children.is_empty();
                let alias = |id: &NodeId| tree.nodes[*id].kind == NodeKind::Name;
                let last = node.children.last().unwrap();
                assert!(
                    node.children.iter().take(2).any(word)
                        || node.children.iter().any(read)
                        || alias(last),
                    "{path:?}: {}",
                    &source[node.span.clone()]
                );
                declarations += 1;
            }
        }
    }
    assert!(declarations > 300, "{declarations}");
}
