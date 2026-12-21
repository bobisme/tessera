#[derive(Clone, Copy)]
struct Limits {
    bytes: usize,
    token_bytes: usize,
}

#[derive(Debug)]
struct Error {
    offset: usize,
    code: &'static str,
}

impl Error {
    fn new(offset: usize, code: &'static str) -> Self {
        Self { offset, code }
    }
}

type Parsed<T> = Result<T, Error>;
