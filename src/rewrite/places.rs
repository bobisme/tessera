//! Where programs stand besides `.tes` files: code blocks of pages and of `##`
//! comments, and the strings of Rust files. What is no program stays as it is.
use super::{Left, Rewritten, Rule, rewrite, rewrite_with};
use crate::language::Language;
use crate::syntax_tree::{self, NodeKind};
use std::{collections::BTreeMap, ops::Range};

/// Put this in a comment on the line of a Rust string or above it, and its old forms
/// stay, for a test that is about them. Above a function it holds for all of its
/// strings, and with `:file` for the whole file.
pub const KEEP: &str = "rewrite:keep";

/// A program, and the blocks in its comments.
pub fn program(text: &str) -> Result<Rewritten, Left> {
    let mut out = rewrite(text)?;
    if text.contains("## ```") {
        let inside = page(&out.text, "##");
        out.text = inside.text;
        merge(&mut out.sites, inside.sites);
        out.left.extend(inside.left);
    }
    Ok(out)
}

fn merge(sites: &mut BTreeMap<Rule, usize>, more: BTreeMap<Rule, usize>) {
    for (rule, count) in more {
        *sites.entry(rule).or_default() += count;
    }
}

/// The blocks of a page between lines of backticks. In a program each line of them
/// starts with `prefix`.
pub fn page(text: &str, prefix: &str) -> Rewritten {
    let mut out = Rewritten::default();
    let mut block: Option<(usize, String, Vec<&str>)> = None;
    let bare = |line: &str| -> Option<(String, String)> {
        let rest = line.trim_start().strip_prefix(prefix)?;
        let start = line.len() - rest.len();
        let space = rest.len() - rest.trim_start_matches(' ').len();
        Some((line[..start].to_owned(), rest[space..].to_owned()))
    };
    for (number, line) in text.split_inclusive('\n').enumerate() {
        let fence = bare(line).filter(|(_, rest)| rest.starts_with("```"));
        let Some((_, start, lines)) = &mut block else {
            out.text.push_str(line);
            if fence.is_some() {
                let indent = line.len() - line.trim_start_matches([' ', '#']).len();
                block = Some((number + 2, line[..indent].to_owned(), vec![]));
            }
            continue;
        };
        if fence.is_none() && line.trim_start().starts_with(prefix) {
            lines.push(line);
            continue;
        }
        // The lines without what stands before each of them.
        let strip = |line: &str| {
            let line = line.strip_prefix(&**start);
            line.map(str::to_owned)
        };
        let inside: Option<Vec<_>> = lines
            .iter()
            .map(
                |line| match line.trim_end().len() <= start.trim_end().len() {
                    true => Some("\n".to_owned()),
                    false => strip(line),
                },
            )
            .collect();
        let new = inside.and_then(|lines| whole(&lines.concat(), &|_| false));
        match new {
            Some(new) if !new.sites.is_empty() => {
                for (old, new) in lines.iter().zip(new.text.split_inclusive('\n')) {
                    if new == "\n" {
                        out.text.push_str(old);
                    } else {
                        out.text.push_str(start);
                        out.text.push_str(new);
                    }
                }
                let more = new.text.split_inclusive('\n').skip(lines.len());
                debug_assert_eq!(more.count(), 0);
                merge(&mut out.sites, new.sites);
                let first = block.as_ref().unwrap().0;
                out.left.extend(new.left.into_iter().map(|left| Left {
                    line: left.line + first - 1,
                    ..left
                }));
            }
            _ => lines.iter().for_each(|line| out.text.push_str(line)),
        }
        out.text.push_str(line);
        block = None;
    }
    if let Some((.., lines)) = block {
        lines.iter().for_each(|line| out.text.push_str(line));
    }
    out
}

/// The new text of a program that defines something. None for what is none, such as an
/// expression, a message or a result.
fn whole(text: &str, hole: &dyn Fn(&str) -> bool) -> Option<Rewritten> {
    if !text.contains('←') {
        return None;
    }
    let tree = syntax_tree::parse(text, Language::Today);
    let mut items = tree.nodes[tree.root].children.iter();
    if !tree.problems.is_empty() || !items.any(|&id| tree.nodes[id].kind == NodeKind::Definition) {
        return None;
    }
    // Lines that go on in another column would leave a Rust string or a page.
    let new = rewrite_with(text, hole).ok()?;
    Some(new)
}

/// The programs in the strings of a Rust file. Escapes and line breaks in a string
/// stay, since only what changes is replaced.
pub fn rust(text: &str) -> Rewritten {
    let mut out = Rewritten::default();
    if text.contains(&format!("{KEEP}:file")) {
        out.text = text.to_owned();
        return out;
    }
    let kept = kept(text);
    let mut at = 0;
    for string in strings(text) {
        let line = text[..string.span.start].matches('\n').count() + 1;
        let why = if kept.iter().any(|lines| lines.contains(&line)) {
            Err("a mark keeps it")
        } else {
            string.rewrite(text).ok_or("no program")
        };
        let (new, sites, left) = match why {
            Ok(new) => new,
            Err(why) => {
                let inside = &text[string.inside.clone()];
                if inside.contains(['←', '→', '↦', '∥']) {
                    let start: String = inside.chars().take(60).collect();
                    let why = format!("{why}: {}", start.replace('\n', "\\n"));
                    out.skipped.push(Left { line, why });
                }
                continue;
            }
        };
        out.text.push_str(&text[at..string.span.start]);
        out.text.push_str(&new);
        at = string.span.end;
        merge(&mut out.sites, sites);
        out.left.extend(left.into_iter().map(|left| Left {
            line: left.line + line - 1,
            ..left
        }));
    }
    out.text.push_str(&text[at..]);
    out
}

/// Patterns of `.replace` that fewer strings of the same file and texts of `others`
/// have than before. Such a test can go on without testing anything. `others` are
/// other files before and after, as this one is.
pub fn lost_patterns(before: &str, after: &str, others: &[(&str, &str)]) -> Vec<Left> {
    let (old, new) = (strings(before), strings(after));
    if old.len() != new.len() {
        return vec![];
    }
    let mut lost = vec![];
    for (at, (pattern, now)) in old.iter().zip(&new).enumerate() {
        let call = before[..pattern.span.start].trim_end();
        let (from, to) = (&before[pattern.inside.clone()], &after[now.inside.clone()]);
        if from.is_empty() || !call.ends_with(".replace(") && !call.ends_with(".replacen(") {
            continue;
        }
        let among = |strings: &[Literal], file: &str, pattern: &str| {
            let others = strings.iter().enumerate().filter(|(i, _)| *i != at);
            let has = others.filter(|(_, string)| file[string.inside.clone()].contains(pattern));
            has.count()
        };
        let had = others.iter().filter(|(old, _)| old.contains(from)).count();
        let has = others.iter().filter(|(_, new)| new.contains(to)).count();
        if had + among(&old, before, from) > has + among(&new, after, to) {
            lost.push(Left {
                line: before[..pattern.span.start].matches('\n').count() + 1,
                why: format!("fewer texts have this pattern now: {from}"),
            });
        }
    }
    lost
}

/// The lines, counted from one, whose strings stay.
fn kept(text: &str) -> Vec<Range<usize>> {
    let lines: Vec<_> = text.lines().collect();
    let marks = (0..lines.len()).filter(|&at| lines[at].contains(KEEP));
    marks
        .map(|mark| {
            let below = |line: &&&str| !line.trim_start().starts_with(['#', '/']);
            let next = lines[mark + 1..].iter().find(below);
            let head = next.map_or("", |line| line);
            let indent = &head[..head.len() - head.trim_start().len()];
            let words = head
                .trim_start()
                .split(['(', '<'])
                .next()
                .unwrap_or_default();
            let end = words.split(' ').any(|word| word == "fn").then(|| {
                let close = format!("{indent}}}");
                let mut rest = lines[mark..].iter();
                rest.position(|line| **line == close)
            });
            match end.flatten() {
                Some(lines) => mark + 1..mark + lines + 2,
                None => mark + 1..mark + 3,
            }
        })
        .collect()
}

/// A string literal of a Rust file.
struct Literal {
    span: Range<usize>,
    /// Between the quotes.
    inside: Range<usize>,
    raw: bool,
    /// Whether a macro such as `format!` fills in its braces.
    template: bool,
}

/// What `rewrite` gives for a literal: its new text, and what [`Rewritten`] has.
type New = (String, BTreeMap<Rule, usize>, Vec<Left>);

impl Literal {
    fn rewrite(&self, file: &str) -> Option<New> {
        let raw = &file[self.inside.clone()];
        // The value, and the offset in `raw` of each of its bytes.
        let (mut value, mut from) = (String::new(), vec![]);
        let mut rest = raw;
        while let Some(next) = rest.chars().next() {
            let start = raw.len() - rest.len();
            let (character, len) = if self.raw || next != '\\' {
                (Some(next), next.len_utf8())
            } else {
                escape(rest)?
            };
            if let Some(character) = character {
                value.push(character);
                from.resize(value.len(), start);
            }
            rest = &rest[len..];
        }
        from.push(raw.len());
        let (text, holes) = match self.template {
            true => hide(&value)?,
            false => (value.clone(), vec![]),
        };
        let hole = |name: &str| holes.iter().any(|(hole, _)| hole == name);
        let new = whole(&text, &hole)?;
        if new.sites.is_empty() {
            return (!new.left.is_empty()).then(|| {
                let old = file[self.span.clone()].to_owned();
                (old, new.sites, new.left)
            });
        }
        let new_value = match self.template {
            true => show(&new.text, &holes),
            false => new.text,
        };
        // A string that breaks its lines in the source goes on doing so.
        let breaks = value.contains('\n') && !raw.contains("\\n") && !raw.contains("\\\n");
        let mut out = file[self.span.start..self.inside.start].to_owned();
        let mut at = 0;
        for (old, text) in changes(&value, &new_value) {
            out.push_str(&raw[at..from[old.start]]);
            for character in text.chars() {
                match character {
                    '\\' | '"' if !self.raw => out.extend(['\\', character]),
                    '\n' if !self.raw && !breaks => out.push_str("\\n"),
                    _ => out.push(character),
                }
            }
            at = from[old.end];
        }
        out.push_str(&raw[at..]);
        out.push_str(&file[self.inside.end..self.span.end]);
        Some((out, new.sites, new.left))
    }
}

/// A character that stands behind a backslash and the length of the escape. A break of
/// the line in the source is no character.
fn escape(text: &str) -> Option<(Option<char>, usize)> {
    let mut characters = text.char_indices().skip(1);
    let (_, kind) = characters.next()?;
    Some(match kind {
        'n' => (Some('\n'), 2),
        't' => (Some('\t'), 2),
        'r' => (Some('\r'), 2),
        '0' => (Some('\0'), 2),
        '\\' | '"' | '\'' => (Some(kind), 2),
        'x' => {
            let code = u8::from_str_radix(text.get(2..4)?, 16).ok()?;
            (Some(char::from(code)), 4)
        }
        'u' => {
            let end = text.find('}')?;
            let code = text.get(3..end)?.replace('_', "");
            (
                char::from_u32(u32::from_str_radix(&code, 16).ok()?),
                end + 1,
            )
        }
        '\n' | '\r' => {
            let rest = text[1..].trim_start_matches([' ', '\t', '\n', '\r']);
            (None, text.len() - rest.len())
        }
        _ => return None,
    })
}

/// A template with a name of its own for each `{…}`, and those names.
fn hide(text: &str) -> Option<(String, Vec<(String, String)>)> {
    let (mut out, mut holes) = (String::new(), vec![]);
    let mut rest = text;
    while let Some(at) = rest.find(['{', '}']) {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        if rest.starts_with("{{") || rest.starts_with("}}") {
            out.push_str(&rest[..1]);
            rest = &rest[2..];
            continue;
        }
        let end = rest.find('}').filter(|_| rest.starts_with('{'))? + 1;
        let name = format!("hole{}q", holes.len());
        if text.contains(&name) {
            return None;
        }
        out.push_str(&name);
        holes.push((name, rest[..end].to_owned()));
        rest = &rest[end..];
    }
    out.push_str(rest);
    Some((out, holes))
}

fn show(text: &str, holes: &[(String, String)]) -> String {
    let mut out = text.replace('{', "{{").replace('}', "}}");
    // The longer names first, so that `hole1q` is not found in `hole11q`.
    for (name, hole) in holes.iter().rev() {
        out = out.replace(name, hole);
    }
    out
}

/// The parts of `old` that `new` replaces, by words.
fn changes(old: &str, new: &str) -> Vec<(Range<usize>, String)> {
    fn words(text: &str) -> Vec<&str> {
        let mut words = vec![];
        let mut start = 0;
        let mut last = None;
        for (at, character) in text.char_indices() {
            let kind = if character.is_alphanumeric() || character == '_' {
                Some(0)
            } else if character.is_whitespace() && character != '\n' {
                Some(1)
            } else {
                None
            };
            if at > 0 && (kind.is_none() || kind != last) {
                words.push(&text[start..at]);
                start = at;
            }
            last = kind;
        }
        if start < text.len() {
            words.push(&text[start..]);
        }
        words
    }
    let (from, to) = (words(old), words(new));
    let offsets: Vec<_> = std::iter::once(0)
        .chain(from.iter().scan(0, |at, word| {
            *at += word.len();
            Some(*at)
        }))
        .collect();
    similar::capture_diff_slices(similar::Algorithm::Myers, &from, &to)
        .into_iter()
        .filter(|op| op.tag() != similar::DiffTag::Equal)
        .map(|op| {
            let (old, new) = (op.old_range(), op.new_range());
            (offsets[old.start]..offsets[old.end], to[new].concat())
        })
        .collect()
}

/// The macros that fill in the braces of a string, and which of their arguments it is.
fn template_argument(name: &str) -> Option<usize> {
    Some(match name {
        "format" | "print" | "println" | "eprint" | "eprintln" | "panic" | "format_args"
        | "unreachable" | "todo" | "unimplemented" => 0,
        "write" | "writeln" | "assert" | "debug_assert" => 1,
        "assert_eq" | "assert_ne" | "debug_assert_eq" | "debug_assert_ne" => 2,
        _ => return None,
    })
}

/// The string literals of a Rust file, without byte strings and those in comments.
fn strings(text: &str) -> Vec<Literal> {
    let bytes = text.as_bytes();
    let mut out = vec![];
    // The macro of each open bracket, and the argument that we are in.
    let mut open: Vec<(Option<&str>, usize)> = vec![];
    let word = |at: usize| {
        let len = text[at..]
            .find(|c: char| !c.is_alphanumeric() && c != '_')
            .unwrap_or(text.len() - at);
        &text[at..at + len]
    };
    let mut name = "";
    let mut called = None;
    let mut at = 0;
    while at < text.len() {
        let rest = &text[at..];
        let next = rest.chars().next().unwrap();
        if rest.starts_with("//") {
            at += rest.find('\n').unwrap_or(rest.len());
        } else if rest.starts_with("/*") {
            let (mut depth, mut end) = (0, 0);
            loop {
                if rest[end..].starts_with("/*") {
                    depth += 1;
                    end += 2;
                } else if rest[end..].starts_with("*/") {
                    depth -= 1;
                    end += 2;
                } else {
                    end += rest[end..].chars().next().map_or(0, char::len_utf8);
                }
                if depth == 0 || end >= rest.len() {
                    break;
                }
            }
            at += end;
        } else if next == '\'' {
            // A character or a lifetime.
            let inside = &rest[1..];
            let character = inside.chars().next().map_or(0, char::len_utf8);
            at += if inside.starts_with('\\') {
                1 + 2 + inside[2..].find('\'').unwrap_or(0) + 1
            } else if inside[character..].starts_with('\'') {
                character + 2
            } else {
                1
            };
        } else if next == '"' {
            let mut end = at + 1;
            while end < text.len() && bytes[end] != b'"' {
                end += if bytes[end] == b'\\' { 2 } else { 1 };
            }
            let end = end.min(text.len() - 1);
            let bytes_before =
                matches!(name, "b" | "c") && at > 0 && bytes[at - 1] == name.as_bytes()[0];
            if !bytes_before {
                out.push(literal(at..end + 1, at + 1..end, false, &open));
            }
            (name, called) = ("", None);
            at = end + 1;
        } else if next.is_alphabetic() || next == '_' {
            let found = word(at);
            let after = &text[at + found.len()..];
            let hashes = after.len() - after.trim_start_matches('#').len();
            if matches!(found, "r" | "br" | "cr") && after[hashes..].starts_with('"') {
                let start = at + found.len() + hashes + 1;
                let close = format!("\"{}", "#".repeat(hashes));
                let end = text[start..].find(&close).map_or(text.len(), |n| start + n);
                let whole = (end + close.len()).min(text.len());
                if found == "r" {
                    out.push(literal(at..whole, start..end, true, &open));
                }
                at = whole;
                (name, called) = ("", None);
                continue;
            }
            name = found;
            called = None;
            at += found.len();
        } else {
            match next {
                '!' => called = Some(name),
                '(' | '[' | '{' => {
                    open.push((called, 0));
                    called = None;
                }
                ')' | ']' | '}' => {
                    open.pop();
                }
                ',' => {
                    if let Some((_, argument)) = open.last_mut() {
                        *argument += 1;
                    }
                }
                _ => {}
            }
            if !next.is_whitespace() && next != '!' {
                (name, called) = ("", None);
            }
            at += next.len_utf8();
        }
    }
    out
}

fn literal(
    span: Range<usize>,
    inside: Range<usize>,
    raw: bool,
    open: &[(Option<&str>, usize)],
) -> Literal {
    let template = open.last().is_some_and(|(name, argument)| {
        name.and_then(template_argument)
            .is_some_and(|at| *argument >= at)
    });
    Literal {
        span,
        inside,
        raw,
        template,
    }
}
