use super::{Error, Limits, Parsed};
use std::borrow::Cow;

/// The offset and the next character after white space, -1 at the end, or -1
/// less the code of an error.
pub(super) fn next(bytes: &[u8], offset: usize, limits: Limits, open: bool) -> (usize, i64) {
    look(bytes, offset, limits, open).unwrap_or_else(|error| (error.offset, -1 - error.number()))
}

/// The offset after a token, zero and its text; or the offset and code of an
/// error.
pub(super) fn read(
    bytes: &[u8],
    offset: usize,
    limits: Limits,
    open: bool,
) -> (usize, i64, Cow<'_, str>) {
    match token(bytes, offset, limits, open) {
        Ok((offset, text)) => (offset, 0, text),
        Err(error) => (error.offset, error.number(), "".into()),
    }
}

impl Error {
    /// The codes of `codeName` in `stdlib/1/json.tes`.
    fn number(&self) -> i64 {
        match self.code {
            "needMore" => 1,
            "unexpectedEnd" => 2,
            "syntax" => 3,
            "byteLimit" => 4,
            "tokenLimit" => 5,
            "invalidUtf8" => 6,
            "invalidScalar" => 7,
            code => unreachable!("JSON lexer code {code}"),
        }
    }
}

fn look(bytes: &[u8], offset: usize, limits: Limits, open: bool) -> Parsed<(usize, i64)> {
    let mut reader = Reader {
        bytes,
        offset,
        limits,
        open,
    };
    reader.whitespace()?;
    if reader.peek()?.is_none() {
        reader.check_boundary()?;
        return Ok((reader.offset, -1));
    }
    Ok((reader.offset, i64::from(u32::from(reader.scalar(None)?))))
}

pub(super) fn token(
    bytes: &[u8],
    offset: usize,
    limits: Limits,
    open: bool,
) -> Parsed<(usize, Cow<'_, str>)> {
    let mut reader = Reader {
        bytes,
        offset,
        limits,
        open,
    };
    let spelling = match reader.required()? {
        b'"' => reader.string()?,
        b'n' => {
            reader.literal(b"null")?;
            "null".into()
        }
        b't' => {
            reader.literal(b"true")?;
            "true".into()
        }
        b'f' => {
            reader.literal(b"false")?;
            "false".into()
        }
        b'-' | b'0'..=b'9' => reader.number()?,
        _ => return Err(reader.invalid_here("syntax")),
    };
    Ok((reader.offset, spelling))
}

struct Reader<'a> {
    bytes: &'a [u8],
    offset: usize,
    limits: Limits,
    open: bool,
}

impl<'a> Reader<'a> {
    fn peek(&self) -> Parsed<Option<u8>> {
        if self.offset == self.bytes.len() {
            Ok(None)
        } else if self.offset == self.limits.bytes {
            Err(Error::new(self.offset, "byteLimit"))
        } else {
            Ok(Some(self.bytes[self.offset]))
        }
    }

    fn required(&self) -> Parsed<u8> {
        self.peek()?.ok_or_else(|| {
            let code = if self.open {
                "needMore"
            } else {
                "unexpectedEnd"
            };
            Error::new(self.offset, code)
        })
    }

    fn check_boundary(&self) -> Parsed<()> {
        if self.open && self.offset == self.bytes.len() {
            Err(Error::new(self.offset, "needMore"))
        } else {
            Ok(())
        }
    }

    fn whitespace(&mut self) -> Parsed<()> {
        while matches!(self.peek()?, Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.offset += 1;
        }
        Ok(())
    }

    fn invalid_here(&self, code: &'static str) -> Error {
        // Inspect at most the scalar at the failing byte. An unrelated bad
        // sequence later in the input must not replace this error.
        match self.scalar(None) {
            Ok(_) => Error::new(self.offset, code),
            Err(error) => error,
        }
    }

    fn token_end(&self, start: usize) -> usize {
        start.saturating_add(self.limits.token_bytes)
    }

    fn token_byte(&self, start: usize) -> Parsed<u8> {
        let byte = self.required()?;
        if self.offset == self.token_end(start) {
            return Err(Error::new(self.offset, "tokenLimit"));
        }
        Ok(byte)
    }

    fn scalar(&self, token_start: Option<usize>) -> Parsed<char> {
        let byte = match token_start {
            Some(start) => self.token_byte(start)?,
            None => self.required()?,
        };
        let width = match byte {
            0..=0x7f => return Ok(char::from(byte)),
            0xc2..=0xdf => 2,
            0xe0..=0xef => 3,
            0xf0..=0xf4 => 4,
            _ => return Err(Error::new(self.offset, "invalidUtf8")),
        };
        let token_end = token_start.map_or(usize::MAX, |start| self.token_end(start));
        let cap = self.limits.bytes.min(token_end);
        let end = (self.offset + width).min(self.bytes.len()).min(cap);
        match std::str::from_utf8(&self.bytes[self.offset..end]) {
            Ok(text) => Ok(text.chars().next().expect("nonempty decoded scalar")),
            Err(error) if error.error_len().is_none() && end == cap && end < self.bytes.len() => {
                let code = if cap == self.limits.bytes {
                    "byteLimit"
                } else {
                    "tokenLimit"
                };
                Err(Error::new(cap, code))
            }
            Err(error) if self.open && error.error_len().is_none() && end == self.bytes.len() => {
                Err(Error::new(self.offset, "needMore"))
            }
            Err(_) => Err(Error::new(self.offset, "invalidUtf8")),
        }
    }

    fn literal(&mut self, spelling: &[u8]) -> Parsed<()> {
        let start = self.offset;
        for &expected in spelling {
            if self.token_byte(start)? != expected {
                return Err(self.invalid_here("syntax"));
            }
            self.offset += 1;
        }
        Ok(())
    }

    fn eat_token(&mut self, start: usize, condition: impl FnOnce(u8) -> bool) -> Parsed<bool> {
        if self.peek()?.is_some_and(condition) {
            self.token_byte(start)?;
            self.offset += 1;
            Ok(true)
        } else {
            Ok(false)
        }
    }

    fn digits(&mut self, start: usize) -> Parsed<()> {
        if !self.required()?.is_ascii_digit() {
            return Err(self.invalid_here("syntax"));
        }
        while self.eat_token(start, |b| b.is_ascii_digit())? {}
        Ok(())
    }

    fn number(&mut self) -> Parsed<Cow<'a, str>> {
        let start = self.offset;
        self.eat_token(start, |b| b == b'-')?;
        if self.eat_token(start, |b| b == b'0')? {
            if self.peek()?.is_some_and(|b| b.is_ascii_digit()) {
                return Err(Error::new(self.offset, "syntax"));
            }
        } else {
            self.digits(start)?;
        }
        if self.eat_token(start, |b| b == b'.')? {
            self.digits(start)?;
        }
        if self.eat_token(start, |b| matches!(b, b'e' | b'E'))? {
            self.eat_token(start, |b| matches!(b, b'+' | b'-'))?;
            self.digits(start)?;
        }
        self.check_boundary()?;
        let spelling = std::str::from_utf8(&self.bytes[start..self.offset]).expect("ASCII number");
        Ok(spelling.into())
    }

    fn string(&mut self) -> Parsed<Cow<'a, str>> {
        let start = self.offset;
        self.token_byte(start)?;
        self.offset += 1;
        let mut text = String::new();
        // The characters from here to `offset` stand for themselves and are
        // valid UTF-8, but are not in `text` yet.
        let mut plain = self.offset;
        let bytes = self.bytes;
        let run = |from, to| std::str::from_utf8(&bytes[from..to]).expect("checked characters");
        loop {
            let byte = self.token_byte(start)?;
            match byte {
                b'"' => {
                    let rest = run(plain, self.offset);
                    self.offset += 1;
                    return Ok(if text.is_empty() {
                        rest.into()
                    } else {
                        text.push_str(rest);
                        text.into()
                    });
                }
                b'\\' => {
                    text.push_str(run(plain, self.offset));
                    text.push(self.escape(start)?);
                    plain = self.offset;
                }
                0..=0x1f => {
                    return Err(Error::new(self.offset, "syntax").with_detail(
                        self.offset + 1,
                        r"control character (\u0000-\u001F) found while parsing a string",
                    ));
                }
                _ => self.offset += self.scalar(Some(start))?.len_utf8(),
            }
        }
    }

    fn escape(&mut self, start: usize) -> Parsed<char> {
        let escape = self.offset;
        self.offset += 1;
        let byte = self.token_byte(start)?;
        self.offset += 1;
        Ok(match byte {
            b'"' | b'\\' | b'/' => char::from(byte),
            b'b' => '\u{8}',
            b'f' => '\u{c}',
            b'n' => '\n',
            b'r' => '\r',
            b't' => '\t',
            b'u' => return self.unicode_escape(start, escape),
            _ => {
                self.offset -= 1;
                return Err(self.invalid_here("syntax"));
            }
        })
    }

    fn unicode_escape(&mut self, start: usize, escape: usize) -> Parsed<char> {
        let first = self.hex_quad(start)?;
        let invalid =
            |offset, message| Error::new(escape, "invalidScalar").with_detail(offset, message);
        let lone = "lone leading surrogate in hex escape";
        if let Some(ch) = char::from_u32(first) {
            return Ok(ch);
        }
        if first >= 0xdc00 {
            return Err(invalid(self.offset, lone));
        }
        for expected in *b"\\u" {
            self.check_boundary()?;
            if !self.eat_token(start, |b| b == expected)? {
                return Err(if self.offset == self.bytes.len() {
                    invalid(self.offset, "EOF while parsing a string")
                } else {
                    invalid(self.offset + 1, "unexpected end of hex escape")
                });
            }
        }
        let second = self.hex_quad(start)?;
        if !(0xdc00..=0xdfff).contains(&second) {
            return Err(invalid(self.offset, lone));
        }
        let scalar = 0x10000 + ((first - 0xd800) << 10) + (second - 0xdc00);
        Ok(char::from_u32(scalar).expect("valid surrogate pair"))
    }

    fn hex_quad(&mut self, start: usize) -> Parsed<u32> {
        let mut value = 0;
        for _ in 0..4 {
            let byte = self.token_byte(start)?;
            let Some(digit) = char::from(byte).to_digit(16) else {
                return Err(self.invalid_here("syntax"));
            };
            self.offset += 1;
            value = value * 16 + digit;
        }
        Ok(value)
    }
}
