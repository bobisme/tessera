/// Encode one string token, stopping before an over-budget fragment.
pub(crate) fn string(text: &str, cap: usize) -> Option<String> {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut output = String::new();
    let mut emit = |fragment: &str| {
        if fragment.len() <= cap - output.len() {
            output.push_str(fragment);
            Some(())
        } else {
            None
        }
    };
    emit("\"")?;
    for ch in text.chars() {
        let mut utf8 = [0; 4];
        let mut control = *b"\\u0000";
        let spelling = match ch {
            '"' => "\\\"",
            '\\' => "\\\\",
            '\u{8}' => "\\b",
            '\u{c}' => "\\f",
            '\n' => "\\n",
            '\r' => "\\r",
            '\t' => "\\t",
            '\u{0}'..='\u{1f}' => {
                let byte = ch as usize;
                control[4] = HEX[byte >> 4];
                control[5] = HEX[byte & 15];
                std::str::from_utf8(&control).expect("ASCII escape")
            }
            _ => ch.encode_utf8(&mut utf8),
        };
        emit(spelling)?;
    }
    emit("\"")?;
    Some(output)
}
