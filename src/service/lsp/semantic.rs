//! Semantic tokens: the shared scanner's lexical kinds, refined for names by
//! the resolver, so every client highlights exactly what Tessera reads.
use serde_json::{Value, json};
use std::collections::HashMap;
use tessera::source::{self, Kind as Lex};
use tessera::{
    language::Language,
    names::{self, Kind},
};

const TYPES: &[&str] = &[
    "namespace",
    "type",
    "typeParameter",
    "parameter",
    "variable",
    "enumMember",
    "function",
    "property",
    "keyword",
    "comment",
    "string",
    "number",
    "operator",
];
const MODIFIERS: &[&str] = &["declaration", "defaultLibrary", "documentation", "public"];

fn ty(name: &str) -> u32 {
    TYPES.iter().position(|t| *t == name).unwrap() as u32
}

const DECLARATION: u32 = 1;
const LIBRARY: u32 = 2;
const DOCUMENTATION: u32 = 4;
const PUBLIC: u32 = 8;

pub(super) fn legend() -> Value {
    json!({"tokenTypes":TYPES,"tokenModifiers":MODIFIERS})
}

/// The encoded `data` array for `textDocument/semanticTokens/full`.
pub(super) fn tokens(text: &str, language: Language) -> Vec<u32> {
    let lines: Vec<&str> = text.split('\n').collect();
    // (line, byte start) → (type, modifiers) for every resolved name.
    let mut resolved: HashMap<(usize, usize), (u32, u32)> = HashMap::new();
    for s in names::symbols(text, language) {
        let namespace = lines
            .get(s.declaration.line)
            .is_some_and(|l| !l.contains('('));
        let kind = match s.kind {
            Kind::Definition => "function",
            Kind::Parameter => "parameter",
            Kind::Binding | Kind::Index => "variable",
            Kind::Shape => "typeParameter",
            Kind::Type => "type",
            Kind::Constructor => "enumMember",
            Kind::Import if namespace => "namespace",
            Kind::Import if s.name.starts_with(char::is_uppercase) => "type",
            Kind::Import => "function",
        };
        let public = if s.public { PUBLIC } else { 0 };
        for span in s.occurrences() {
            let declared = if span == s.declaration {
                DECLARATION
            } else {
                0
            };
            resolved.insert((span.line, span.start), (ty(kind), public | declared));
        }
    }
    let keywords: Vec<&str> = names::keywords().collect();
    let scanned = source::scan(text);
    // (line, byte column, byte length, type, modifiers), in source order.
    let mut out: Vec<(usize, usize, usize, u32, u32)> = vec![];
    let toks = &scanned.tokens;
    for (i, t) in toks.iter().enumerate() {
        let word = &text[t.span.clone()];
        let at = (t.line, t.column);
        let class = match t.kind {
            Lex::Comment => Some((ty("comment"), 0)),
            Lex::Doc => Some((ty("comment"), DOCUMENTATION)),
            Lex::Text | Lex::Rune => Some((ty("string"), 0)),
            Lex::Number => Some((ty("number"), 0)),
            Lex::Wildcard => Some((ty("keyword"), 0)),
            Lex::Symbol if matches!(word, "(" | ")" | "[" | "]" | "⟨" | "⟩" | ",") => None,
            Lex::Symbol => Some((ty("operator"), 0)),
            Lex::Name => {
                let near =
                    |k: Option<usize>| k.and_then(|k| toks.get(k)).map(|t| &text[t.span.clone()]);
                if let Some(&found) = resolved.get(&at) {
                    Some(found)
                } else if keywords.contains(&word) {
                    Some((ty("keyword"), 0))
                } else if near(i.checked_sub(1)) == Some(".") || near(Some(i + 1)) == Some(":") {
                    Some((ty("property"), 0))
                } else if tessera::modules::PRELUDE.contains(&word) {
                    let kind = if word.starts_with(char::is_uppercase) {
                        "type"
                    } else {
                        "function"
                    };
                    Some((ty(kind), LIBRARY))
                } else if word.starts_with(char::is_uppercase) {
                    Some((ty("type"), 0))
                } else {
                    None
                }
            }
        };
        let Some((kind, modifiers)) = class else {
            continue;
        };
        // One token per line: clients need not support multiline tokens.
        for (k, part) in word.split('\n').enumerate() {
            let part = part.trim_end_matches('\r');
            let column = if k == 0 { t.column } else { 0 };
            if !part.is_empty() {
                out.push((t.line + k, column, part.len(), kind, modifiers));
            }
        }
    }
    let utf16 = |line: usize, byte: usize| {
        lines
            .get(line)
            .map_or(0, |l| l[..byte.min(l.len())].encode_utf16().count())
    };
    let mut data = Vec::with_capacity(out.len() * 5);
    let (mut last_line, mut last_start) = (0, 0);
    for (line, column, len, kind, modifiers) in out {
        let start = utf16(line, column);
        let length = utf16(line, column + len) - start;
        let delta = if line == last_line {
            start - last_start
        } else {
            start
        };
        data.extend([
            (line - last_line) as u32,
            delta as u32,
            length as u32,
            kind,
            modifiers,
        ]);
        (last_line, last_start) = (line, start);
    }
    data
}
