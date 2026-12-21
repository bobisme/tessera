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
                Some((head, ty, tail))
            });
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

#[allow(dead_code)]
fn parse_typed(source: &str) -> Result<tessera::composite::Program, String> {
    tessera::composite::Program::parse(&typed(source))
}
