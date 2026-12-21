pub(super) fn words(
    host: &mut Bindings<'_>,
    value: &Scalar,
    limits: &Scalar,
    site: Site,
) -> Result<Scalar, NativeFailure> {
    let Scalar::Tuple(limits) = limits else {
        unreachable!("checked word limits")
    };
    let [bytes, word, keys] = &**limits else {
        unreachable!("checked limit fields")
    };
    let limit = |value| {
        usize::try_from(int(value)).map_err(|_| {
            site.fail(
                FailureClass::Precondition,
                "word frequency limits must be nonnegative and in range",
            )
        })
    };
    let mut counter = words::WordCounter::new(limit(bytes)?, limit(word)?, limit(keys)?);
    let invalid = |error| Issue::new(site, "unicodeWordFrequencies", error);
    Ok(consume(host, Stream::take(value, site)?, |pull| {
        while let Some(chunk) = pull()? {
            counter.push(&chunk).map_err(invalid)?;
        }
        counter.finish().map_err(invalid)
    }))
}

fn lowercase_word(word: &str) -> String {
    let mut output = String::new();
    let mut cased_before = false;
    for (index, ch) in word.char_indices() {
        if ch == 'Σ'
            && cased_before
            && !word[index + ch.len_utf8()..]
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
