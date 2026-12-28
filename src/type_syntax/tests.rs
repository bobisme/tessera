use super::*;
use crate::language::Language;
use crate::syntax_tree::{NodeKind, Tree};

fn shown(ty: &Type<'_>) -> String {
    let all = |types: &[Type<'_>]| types.iter().map(shown).collect::<Vec<_>>().join(" ");
    match &ty.shape {
        Shape::Name => ty.text.into(),
        Shape::Bounded(lo, hi) => format!("{lo}..{hi}"),
        Shape::Parameter(name) => format!("'{name}"),
        Shape::Applied(head, types) => format!("({head} {})", all(types)),
        Shape::Instance(head, types) => format!("{head}[{}]", all(types)),
        Shape::Array(array) => {
            let lengths = array.lengths.iter().flatten();
            let lengths = lengths.map(|length| match length {
                Length::Any => "_".into(),
                Length::Fixed(length) => length.to_string(),
                Length::Named(name) => (*name).into(),
                Length::Product(text) => format!("*{text}"),
                Length::Unknown(text) => format!("?{text}"),
            });
            let lengths: Vec<_> = lengths.collect();
            format!("({} [{}])", shown(&array.item), lengths.join(" "))
        }
        Shape::Either(types) => format!("either({})", all(types)),
        Shape::Function(types, result) => format!("fn({} => {})", all(types), shown(result)),
        Shape::Record(fields) => {
            let fields = fields
                .iter()
                .map(|(name, ty)| format!("{name}={}", shown(ty)));
            format!("⟨{}⟩", fields.collect::<Vec<_>>().join(" "))
        }
        Shape::Tuple(types) => format!("tuple({})", all(types)),
        Shape::Broken(why) => format!("!{why}"),
        Shape::Unknown => format!("?{}", ty.text),
    }
}

#[test]
fn every_form_gives_a_tree() {
    for (text, tree) in [
        (" Int ", "Int"),
        ("Int[0..9]", "0..9"),
        ("Int[9..0]", "Int[9..0]"),
        ("Seq Int", "(Seq Int)"),
        ("Seq Seq Int", "(Seq (Seq Int))"),
        ("Option (Seq Int)", "(Option (Seq Int))"),
        ("Map (Int, Bool) Seq Int", "(Map tuple(Int Bool) (Seq Int))"),
        ("Result Int", "(Result Int !missing product member type)"),
        ("Transition Seq Int", "(Transition (Seq Int))"),
        ("Transition Int String", "(Transition Int String)"),
        ("ErrorSet (IOError, Bad)", "either(IOError Bad)"),
        ("ErrorSet IOError", "?ErrorSet IOError"),
        ("Type a", "'a"),
        ("Pair[Int, Seq Bool]", "Pair[Int (Seq Bool)]"),
        ("Pair Int Bool", "?Pair Int Bool"),
        // The three ways to write an array give one shape.
        ("Vec Int n", "(Int [n])"),
        ("Matrix (Type a) 2 _", "('a [2 _])"),
        ("Array Int[0..9] [m, 2, _]", "(0..9 [m 2 _])"),
        ("Array Int m", "(Int [])"),
        ("Vec Int a*b", "(Int [*a*b])"),
        ("Matrix Int 2 * n k", "(Int [*2 * n k])"),
        ("Vec Int max(n-2,0)", "(Int [?max(n-2,0)])"),
        ("Vec (Vec Int 2) n", "((Int [2]) [n])"),
        ("()", "tuple()"),
        ("(Int)", "Int"),
        ("((Int, Bool), Unit)", "tuple(tuple(Int Bool) Unit)"),
        ("(Int,)", "tuple(Int)"),
        ("⟨⟩", "⟨⟩"),
        ("⟨a: Int ∥ b: Vec Int _⟩", "⟨a=Int b=(Int [_])⟩"),
        ("⟨a: Int ∥ a: Int⟩", "⟨a=Int a=!duplicate field a⟩"),
        ("⟨1: Int⟩", "⟨1=!invalid field label '1'⟩"),
        ("⟨Int⟩", "⟨Int=!expected product field label: type⟩"),
        ("(Int × Seq Int → Bool)", "fn(Int (Seq Int) => Bool)"),
        ("() → Int", "fn( => Int)"),
        (
            "(Int, Int) → (Int, Int)",
            "fn(tuple(Int Int) => tuple(Int Int))",
        ),
        ("Int × (Int → Int) → Int", "fn(Int fn(Int => Int) => Int)"),
        // bn-321hy
        ("(Int) → (Int)", "fn(Int) => (Int)"),
        ("(Int", "(Int"),
        ("", "!missing product member type"),
    ] {
        assert_eq!(shown(&read(text)), tree, "{text}");
    }
}

/// Every part is a slice of what was read, so that a tool can find its place.
#[test]
fn parts_know_their_places() {
    let text = " Map String (⟨a: Vec Int n ∥ b: Bool⟩) ";
    let place = |part: &str| part.as_ptr() as usize - text.as_ptr() as usize;
    let ty = read(text);
    let Shape::Applied("Map", types) = &ty.shape else {
        panic!("{ty:?}")
    };
    assert_eq!((place(ty.text), place(types[0].text)), (1, 5));
    let record = &types[1];
    assert_eq!(place(record.written) + 1, place(record.text));
    let Shape::Record(fields) = &record.shape else {
        panic!("{record:?}")
    };
    let Shape::Array(array) = &fields[0].1.shape else {
        panic!("{fields:?}")
    };
    let Some([Length::Named(name)]) = array.lengths.as_deref() else {
        panic!("{array:?}")
    };
    assert_eq!(&text[place(name)..][..1], "n");
    assert_eq!(place(name), text.find("n ∥").unwrap());
}

#[test]
fn deep_types_end() {
    for (open, close) in [("(", ",)"), ("Seq (", ")"), ("⟨a: ", "⟩"), ("Int → (", ")")] {
        let text = format!("{}Int{}", open.repeat(400), close.repeat(400));
        let _ = read(&text).layout(true);
        let names = Default::default();
        assert!(crate::composite::scalars::validate_type(&text, &names).is_err());
    }
}

/// The form of a type in words, with one pair of brackets where the source has some.
fn form(ty: &Type<'_>) -> String {
    let list = |types: &[Type<'_>]| types.iter().map(form).collect::<Vec<_>>().join(", ");
    let words = |types: &[Type<'_>]| types.iter().map(form).collect::<Vec<_>>().join(" ");
    let text = match &ty.shape {
        Shape::Name => ty.text.into(),
        Shape::Bounded(lo, hi) => format!("Int[{lo}..{hi}]"),
        Shape::Parameter(name) => format!("Type {name}"),
        Shape::Applied(head, types) => format!("{head} {}", words(types)),
        Shape::Instance(head, types) => format!("{head}[{}]", list(types)),
        Shape::Either(types) => format!("ErrorSet ({})", list(types)),
        Shape::Function(types, result) => {
            let types: Vec<_> = types.iter().map(form).collect();
            let types = if types.is_empty() {
                "()".into()
            } else {
                types.join(" × ")
            };
            format!("{types} → {}", form(result))
        }
        Shape::Array(array) => {
            let lengths: Vec<_> = array
                .lengths
                .iter()
                .flatten()
                .map(|n| n.to_string())
                .collect();
            let lengths = match array.head {
                "Array" => format!("[{}]", lengths.join(", ")),
                _ => lengths.join(" "),
            };
            format!("{} {} {}", array.head, form(&array.item), lengths)
        }
        Shape::Record(fields) => {
            let fields = fields
                .iter()
                .map(|(name, ty)| format!("{name}: {}", form(ty)));
            format!("⟨{}⟩", fields.collect::<Vec<_>>().join(" ∥ "))
        }
        Shape::Tuple(types) if types.len() == 1 => format!("({},)", list(types)),
        Shape::Tuple(types) => format!("({})", list(types)),
        Shape::Broken(why) => format!("broken: {why}"),
        Shape::Unknown => format!("unknown: {}", ty.text),
    };
    match ty.written == ty.text {
        true => text,
        false => format!("({text})"),
    }
}

/// The same for the tree that the tools have.
fn tool_form(tree: &Tree<'_>, id: usize) -> String {
    let node = &tree.nodes[id];
    let parts = || (node.children.iter()).filter(|&&id| tree.nodes[id].kind != NodeKind::Token);
    let all = |between: &str| {
        let parts = parts().map(|&id| tool_form(tree, id));
        parts.collect::<Vec<_>>().join(between)
    };
    match node.kind {
        // The tree hangs the lengths of `Array Int [m, n]` on `Int`.
        NodeKind::TypeApply
            if tree.text(node.children[0]) == "Array"
                && let [head, item] = node.children[..]
                && tree.nodes[item].kind == NodeKind::TypeIndex =>
        {
            let [item, lengths] = tree.nodes[item].children[..] else {
                unreachable!("a type and what stands in brackets")
            };
            [head, item, lengths]
                .map(|id| tool_form(tree, id))
                .join(" ")
        }
        NodeKind::TypeApply => all(" "),
        NodeKind::TypeProduct if tree.text(node.children[1]) == "×" => all(" × "),
        NodeKind::TypeFunction => all(" → "),
        NodeKind::TypeIndex => all(""),
        NodeKind::TypeRange => all(".."),
        NodeKind::List => format!("[{}]", all(", ")),
        NodeKind::Tuple if parts().count() == 1 => format!("({},)", all("")),
        NodeKind::Tuple => format!("({})", all(", ")),
        NodeKind::Group => match all("") {
            text if tree.nodes[*parts().next().unwrap()].kind == NodeKind::Group => text,
            text => format!("({text})"),
        },
        NodeKind::Record => format!("⟨{}⟩", all(" ∥ ")),
        NodeKind::Field => all(": "),
        _ => tree.text(id).split_whitespace().collect(),
    }
}

/// The types that a program states: of parameters, bindings and results, of the
/// payload of cases, and what a second name stands for.
fn stated(tree: &Tree<'_>) -> Vec<usize> {
    let mut types = Vec::new();
    for node in &tree.nodes {
        let kind = |id: usize| tree.nodes[id].kind;
        match (node.kind, &node.children[..]) {
            (NodeKind::TypedParameter, [_, _, ty]) | (NodeKind::Signature, [_, ty]) => {
                types.push(*ty);
            }
            (NodeKind::TypeCase, [_, payload]) => {
                let items = tree.nodes[*payload].children.iter();
                types.extend(items.filter(|&&id| kind(id) != NodeKind::Token));
            }
            (NodeKind::Declaration, children) => {
                let arrow = |&id: &usize| tree.text(id) == "←";
                let keyword = |&id: &usize| tree.text(id) == "type";
                if children.iter().take(3).any(keyword)
                    && let Some(at) = children.iter().position(arrow)
                    && let Some(&ty) = children.get(at + 1)
                    && !matches!(kind(ty), NodeKind::TypeCases | NodeKind::Token)
                {
                    types.push(ty);
                }
            }
            _ => {}
        }
    }
    types
}

/// `src/syntax_tree.rs` reads types for the tools, because they need the place of
/// each token. Both have to know the same forms (bn-3lzjl). A file that the tree
/// cannot read gives fewer types.
#[test]
fn the_tools_read_the_same_types() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut folders: Vec<_> = ["stdlib", "examples", "tests"]
        .map(|name| root.join(name))
        .into();
    let (mut types, mut wrong) = (0, vec![]);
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
            let Ok(source) = std::fs::read_to_string(&path) else {
                continue;
            };
            let tree = crate::syntax_tree::parse(&source, Language::Today);
            for id in stated(&tree) {
                let text = tree.text(id);
                let (compiler, tools) = (form(&read(text)), tool_form(&tree, id));
                types += 1;
                if compiler != tools {
                    let path = path.strip_prefix(root).unwrap().display();
                    wrong.push(format!(
                        "{path}: {text}\n  compiler {compiler}\n  tools    {tools}"
                    ));
                }
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{} of {types}\n{}",
        wrong.len(),
        wrong.join("\n")
    );
    assert!(types > 5800, "only {types} types were found");
}
