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
