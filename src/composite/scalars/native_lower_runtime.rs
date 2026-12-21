fn lowercase(text: &str) -> String {
    let mut output = String::with_capacity(text.len());
    let mut cased_before = false;
    for (index, ch) in text.char_indices() {
        // Final_Sigma skips case-ignorable scalars on both sides. Other
        // root-locale lowercase mappings are independent of context.
        if ch == 'Σ'
            && cased_before
            && !text[index + ch.len_utf8()..]
                .chars()
                .find(|&c| !case_ignorable(c))
                .is_some_and(cased)
        {
            output.push('ς');
        } else if let Some(lower) = lowercase_scalar(ch) {
            output.push_str(lower);
        } else {
            output.push(ch);
        }
        if !case_ignorable(ch) {
            cased_before = cased(ch);
        }
    }
    output
}
