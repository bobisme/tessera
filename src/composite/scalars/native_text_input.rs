// The standalone driver links only std. Accept a JSON array of strings,
// including escaped non-BMP code points, without logging supplied payloads.
fn read_text_arguments(raw: &str) -> Result<Vec<Scalar>, &'static str> {
    const INVALID: &str = "expected a JSON argument array of strings";
    fn token(chars: &mut std::str::Chars<'_>) -> Option<char> {
        chars.find(|c| !matches!(c, ' ' | '\n' | '\r' | '\t'))
    }
    fn hex(chars: &mut impl Iterator<Item = char>) -> Option<u32> {
        (0..4).try_fold(0, |value, _| {
            let digit = chars.next()?.to_digit(16)?;
            Some(value * 16 + digit)
        })
    }
    fn string(chars: &mut impl Iterator<Item = char>) -> Option<String> {
        let mut out = String::new();
        loop {
            let ch = match chars.next()? {
                '"' => return Some(out),
                '\0'..='\u{1f}' => return None,
                '\\' => match chars.next()? {
                    ch @ ('"' | '\\' | '/') => ch,
                    'b' => '\u{8}',
                    'f' => '\u{c}',
                    'n' => '\n',
                    'r' => '\r',
                    't' => '\t',
                    'u' => {
                        let first = hex(chars)?;
                        if (0xd800..=0xdbff).contains(&first) {
                            if chars.next()? != '\\' || chars.next()? != 'u' {
                                return None;
                            }
                            let second = hex(chars)?;
                            if !(0xdc00..=0xdfff).contains(&second) {
                                return None;
                            }
                            char::from_u32(0x10000 + ((first - 0xd800) << 10) + second - 0xdc00)?
                        } else {
                            char::from_u32(first)?
                        }
                    }
                    _ => return None,
                },
                ch => ch,
            };
            out.push(ch);
        }
    }

    let mut chars = raw.chars();
    if token(&mut chars) != Some('[') {
        return Err(INVALID);
    }
    let mut values = Vec::new();
    let mut next = token(&mut chars);
    if next != Some(']') {
        loop {
            if next != Some('"') {
                return Err(INVALID);
            }
            values.push(Scalar::String(string(&mut chars).ok_or(INVALID)?.into()));
            match token(&mut chars) {
                Some(']') => break,
                Some(',') => next = token(&mut chars),
                _ => return Err(INVALID),
            }
        }
    }
    if token(&mut chars).is_some() {
        return Err(INVALID);
    }
    Ok(values)
}
