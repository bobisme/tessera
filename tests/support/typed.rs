/// Put each signature on its own line above the program, entry first.
///
/// `composite::Program` reads the text the module linker emits, not the
/// language users write. Tests that skip the linker do this step themselves.
/// Text that is already in that form is returned unchanged.
#[allow(dead_code)]
fn typed(source: &str) -> String {
    let mut signatures = vec![];
    let mut body = String::new();
    for line in source.split_inclusive('\n') {
        let split = (!line.starts_with(char::is_whitespace))
            .then(|| line.split_once(") : "))
            .flatten()
            .and_then(|(head, rest)| {
                let (ty, tail) = rest.split_once(" ←")?;
                Some((head.to_owned(), ty.to_owned(), tail))
            })
            .or_else(|| typed_parameters(line));
        if let Some((head, ty, tail)) = split {
            let name = head.split('(').next().unwrap().trim();
            // The last definition is the entry.
            signatures.insert(0, format!("{name} : {ty}\n"));
            body.push_str(&format!("{head}) ←{tail}"));
        } else {
            body.push_str(line);
        }
    }
    signatures.concat() + &body
}

/// `f(x: Int, y: Bool) → Int ← …` as `f(x, y`, `Int × Bool → Int` and what follows.
#[allow(dead_code)]
fn typed_parameters(line: &str) -> Option<(String, String, &str)> {
    // The parts of a list between brackets, and what stands after it.
    fn split(text: &str, at: char) -> Option<(Vec<&str>, &str)> {
        let (mut depth, mut start, mut parts) = (0, 0, vec![]);
        for (i, character) in text.char_indices() {
            match character {
                ')' if depth == 0 => {
                    parts.push(&text[start..i]);
                    return Some((parts, &text[i + 1..]));
                }
                '(' | '[' | '⟨' => depth += 1,
                ')' | ']' | '⟩' => depth -= 1,
                _ if character == at && depth == 0 => {
                    parts.push(&text[start..i]);
                    start = i + 1;
                }
                _ => {}
            }
        }
        None
    }
    if line.starts_with(char::is_whitespace) {
        return None;
    }
    let (name, rest) = line.split_once('(')?;
    let (parameters, rest) = split(rest, ',')?;
    let (result, tail) = rest.strip_prefix(" → ")?.split_once(" ←")?;
    let (mut names, mut types) = (vec![], vec![]);
    if parameters == [""] {
        return Some((format!("{name}("), format!("() → {result}"), tail));
    }
    for parameter in parameters {
        // The bracket closes the list, for the same function to split it.
        let parameter = format!("{parameter})");
        let (parts, _) = split(&parameter, ':')?;
        let [name, ty] = parts[..] else {
            return None;
        };
        names.push(name.trim().to_owned());
        types.push(ty.trim().to_owned());
    }
    let types = types.join(" × ");
    Some((
        format!("{name}({}", names.join(", ")),
        format!("{types} → {result}"),
        tail,
    ))
}

// rewrite:keep, this is about the text itself.
#[test]
fn both_forms_of_a_signature_give_the_text_of_the_linker() {
    let linked = "f : (Int → Int) × (Int, Bool) → Int\nf(g, (a, b)) ← g(a)\n";
    assert_eq!(
        typed("f(g, (a, b)) : (Int → Int) × (Int, Bool) → Int ← g(a)\n"),
        linked
    );
    assert_eq!(
        typed("f(g: (Int → Int), (a, b): (Int, Bool)) → Int ← g(a)\n"),
        linked
    );
    assert_eq!(typed("f(x) ← x\n"), "f(x) ← x\n");
    assert_eq!(typed("f() → Int ← 1\n"), "f : () → Int\nf() ← 1\n");
}

#[allow(dead_code)]
fn parse_typed(source: &str) -> Result<tessera::composite::Program, String> {
    tessera::composite::Program::parse(&typed(source))
}
