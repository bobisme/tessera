use super::*;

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
        ("Vec Int a*b", "(Int [?a*b])"),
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
