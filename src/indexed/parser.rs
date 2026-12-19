use super::*;
use std::collections::HashMap;

struct Parser<'a, 's> {
    tokens: &'s [(&'a str, usize)],
    pos: usize,
    helpers: HashMap<&'a str, Reduction>,
    transform: Option<&'a str>,
}

impl Program {
    pub fn parse(source: &str) -> Result<Self, String> {
        let mut tokens = vec![];
        for (line, mut rest) in source.lines().enumerate() {
            while !rest.trim_start().is_empty() {
                rest = rest.trim_start();
                let n = rest
                    .find(|c: char| c == '²' || !(c.is_alphanumeric() || c == '_'))
                    .unwrap_or(rest.len());
                let (token, tail) = rest.split_at(if n == 0 {
                    rest.chars().next().unwrap().len_utf8()
                } else {
                    n
                });
                tokens.push((token, line + 1));
                rest = tail;
            }
        }
        tokens.push(("", source.lines().count().max(1)));
        let mut p = Parser {
            tokens: &tokens,
            pos: 0,
            helpers: HashMap::new(),
            transform: None,
        };
        p.program()
            .map_err(|e| format!("line {}: {e}", p.tokens[p.pos].1))
    }
}

/// Consume one reduction in the enclosing pipeline's token stream.
pub(crate) fn embedded<'a>(
    tokens: &[(&'a str, usize)],
    pos: &mut usize,
) -> Result<(&'a str, Option<&'a str>, Program), String> {
    let at = tokens[*pos..]
        .windows(2)
        .take_while(|w| !matches!(w[0].0, "" | "∥" | "⟩" | "←"))
        .position(|w| w[1].0 == "[")
        .ok_or("expected indexed vector")?
        + *pos;
    let input = tokens[at].0;
    let transform =
        if at >= 2 && tokens[at - 1].0 == "(" && matches!(tokens[at - 2].0, "abs" | "sign") {
            Some(tokens[at - 2].0)
        } else {
            None
        };
    let mut p = Parser {
        tokens,
        pos: *pos,
        helpers: HashMap::new(),
        transform,
    };
    let reduction = p.reduction(input)?;
    *pos = p.pos;
    Ok((
        input,
        transform,
        Program {
            fields: vec![("result".into(), reduction)],
        },
    ))
}

impl<'a> Parser<'a, '_> {
    fn peek(&self) -> &'a str {
        self.tokens[self.pos].0
    }
    fn eat(&mut self, s: &str) -> bool {
        if self.peek() == s {
            self.pos += 1;
            true
        } else {
            false
        }
    }
    fn expect(&mut self, s: &str) -> Result<(), String> {
        if self.eat(s) {
            Ok(())
        } else {
            Err(format!("expected '{s}', got '{}'", self.peek()))
        }
    }
    fn ident(&mut self) -> Result<&'a str, String> {
        let s = self.peek();
        if !s.starts_with(char::is_alphabetic) {
            return Err(format!("expected name, got '{s}'"));
        }
        self.pos += 1;
        Ok(s)
    }
    fn program(&mut self) -> Result<Program, String> {
        loop {
            let name = self.ident()?;
            if self.helpers.contains_key(name) {
                return Err(format!("duplicate function {name}"));
            }
            self.expect("(")?;
            let input = self.ident()?;
            self.expect(")")?;
            self.expect("←")?;
            if self.eat("⟨") {
                let mut fields = vec![];
                loop {
                    let field = self.ident()?;
                    if fields.iter().any(|(f, _)| f == field) {
                        return Err(format!("duplicate field {field}"));
                    }
                    self.expect(":")?;
                    fields.push((field.to_owned(), self.reduction(input)?));
                    if self.eat("⟩") {
                        break;
                    }
                    self.expect("∥")?;
                }
                if self.peek() != "" {
                    return Err("record must be the entry point".into());
                }
                return Ok(Program { fields });
            }
            let r = self.reduction(input)?;
            if self.peek() == "" {
                return Ok(Program {
                    fields: vec![("result".into(), r)],
                });
            }
            self.helpers.insert(name, r);
        }
    }
    fn reduction(&mut self, input: &str) -> Result<Reduction, String> {
        if !self.eat("∑") {
            let name = self.ident()?;
            self.expect("(")?;
            self.expect(input)?;
            self.expect(")")?;
            return self
                .helpers
                .get(name)
                .cloned()
                .ok_or_else(|| format!("unknown reduction {name}"));
        }
        let mut axes = vec![self.ident()?.to_string()];
        if self.eat(",") {
            let second = self.ident()?;
            if second == axes[0] {
                return Err(format!("duplicate index {second}"));
            }
            axes.push(second.into());
        }
        if axes.iter().any(|a| a == input) {
            return Err("index shadows input".into());
        }
        let mut r = Reduction {
            axes,
            nodes: vec![],
        };
        self.expr(&mut r, input, 0, 0)?;
        Ok(r)
    }
    fn expr(
        &mut self,
        r: &mut Reduction,
        input: &str,
        min: u8,
        depth: usize,
    ) -> Result<usize, String> {
        if depth > 64 {
            return Err("expression nested too deeply".into());
        }
        let mut a = if self.eat("(") {
            let id = self.expr(r, input, 0, depth + 1)?;
            self.expect(")")?;
            id
        } else {
            if let Some(transform) = self.transform {
                self.expect(transform)?;
                self.expect("(")?;
            }
            self.expect(input)?;
            self.expect("[")?;
            let index = self.ident()?;
            let k = r
                .axes
                .iter()
                .position(|s| s == index)
                .ok_or_else(|| format!("unbound index {index}"))?;
            self.expect("]")?;
            if self.transform.is_some() {
                self.expect(")")?;
            }
            r.nodes.push(Op::Read(k));
            r.nodes.len() - 1
        };
        loop {
            let op = self.peek();
            let prec = match op {
                "+" | "-" | "−" => 1,
                "×" | "*" => 2,
                "²" => 3,
                _ => break,
            };
            if prec < min {
                break;
            }
            self.pos += 1;
            let b = if op == "²" {
                a
            } else {
                self.expr(r, input, prec + 1, depth + 1)?
            };
            r.nodes.push(match op {
                "+" => Op::Add(a, b),
                "-" | "−" => Op::Sub(a, b),
                _ => Op::Mul(a, b),
            });
            a = r.nodes.len() - 1;
        }
        Ok(a)
    }
}
