#[derive(Clone, Copy)]
struct Limits {
    bytes: usize,
    token_bytes: usize,
}

#[derive(Debug)]
struct Error {
    offset: usize,
    code: &'static str,
    // Stock CLI detail uses the number of bytes consumed; language-level
    // lexer errors continue to report their original offset and code.
    detail: Option<(usize, &'static str)>,
}

impl Error {
    fn new(offset: usize, code: &'static str) -> Self {
        Self {
            offset,
            code,
            detail: None,
        }
    }

    fn with_detail(mut self, consumed: usize, message: &'static str) -> Self {
        self.detail = Some((consumed, message));
        self
    }
}

type Parsed<T> = Result<T, Error>;
