//! Texts made by changing the lines, words and numbers of given texts, and
//! their reduction. A tool that reads a small format refuses almost every
//! random text, but few of these.
use super::{
    Source,
    order::{self, Order},
    shorter,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
    sync::Arc,
};

/// Lines that one growth may add.
const GROWTH: usize = 24;
/// Longest text that grows further.
const LONGEST_TEXT: usize = 4_000;

/// Most numbers of a text that are reduced in pairs.
const PAIRED: usize = 8;

/// The words of a format by where they stand.
#[derive(Default)]
struct Words {
    /// Under the first word of the line and the position.
    by_command: BTreeMap<(String, usize), Vec<String>>,
    by_position: BTreeMap<usize, Vec<String>>,
    all: Vec<String>,
}

/// What the given texts are made of.
pub(super) struct Material {
    texts: Vec<Vec<String>>,
    /// Words between spaces, and runs of letters and digits inside them.
    words: [Words; 2],
    numbers: Vec<String>,
    /// Widths of numbers that start with a zero, as in 08:05.
    padded: BTreeSet<usize>,
    /// Numbers that grow from line to line.
    orders: Vec<Order>,
    /// Whether a text ends with a newline.
    ended: bool,
}

/// Where the words of a line are. `fine` splits `2024-02-01,ann` too.
fn words(line: &str, fine: bool) -> Vec<Range<usize>> {
    let part = |c: char| {
        if fine {
            c.is_alphanumeric() || c == '_'
        } else {
            !c.is_whitespace()
        }
    };
    runs(line, part)
}

fn numbers(line: &str) -> Vec<Range<usize>> {
    runs(line, |c| c.is_ascii_digit())
}

pub(super) fn runs(line: &str, part: impl Fn(char) -> bool) -> Vec<Range<usize>> {
    let mut found = vec![];
    let mut start = None;
    for (at, c) in line.char_indices() {
        match (part(c), start) {
            (true, None) => start = Some(at),
            (false, Some(from)) => {
                found.push(from..at);
                start = None;
            }
            _ => {}
        }
    }
    found.extend(start.map(|from| from..line.len()));
    found
}

fn lines(text: &str) -> (Vec<String>, bool) {
    if text.is_empty() {
        return (vec![], false);
    }
    let ended = text.ends_with('\n');
    let text = text.strip_suffix('\n').unwrap_or(text);
    (text.split('\n').map(str::to_owned).collect(), ended)
}

fn joined(lines: &[String], ended: bool) -> String {
    let mut text = lines.join("\n");
    if ended && !lines.is_empty() {
        text.push('\n');
    }
    text
}

fn with(line: &str, at: &Range<usize>, word: &str) -> String {
    [&line[..at.start], word, &line[at.end..]].concat()
}

fn add(items: &mut Vec<String>, item: &str) {
    if !items.iter().any(|known| known == item) {
        items.push(item.to_owned());
    }
}

impl Material {
    /// None if there is nothing to take from.
    pub(super) fn new<'a>(texts: impl Iterator<Item = &'a str>) -> Option<Self> {
        let mut material = Self {
            texts: vec![],
            words: Default::default(),
            numbers: vec![],
            padded: BTreeSet::new(),
            orders: vec![],
            ended: false,
        };
        for text in texts {
            let (lines, ended) = lines(text);
            material.ended |= ended;
            if lines.is_empty() {
                continue;
            }
            for line in &lines {
                for (known, fine) in material.words.iter_mut().zip([false, true]) {
                    let places = words(line, fine);
                    for (i, place) in places.iter().enumerate() {
                        let word = &line[place.clone()];
                        let first = line[places[0].clone()].to_owned();
                        add(known.by_command.entry((first, i)).or_default(), word);
                        add(known.by_position.entry(i).or_default(), word);
                        add(&mut known.all, word);
                    }
                }
                for place in numbers(line) {
                    let digits = &line[place];
                    add(&mut material.numbers, digits);
                    if digits.len() > 1 && digits.starts_with('0') {
                        material.padded.insert(digits.len());
                    }
                }
            }
            material.texts.push(lines);
        }
        material.orders = order::learn(&material.texts);
        (!material.texts.is_empty()).then_some(material)
    }

    /// Change `text` in one way. `constants` are those of the program.
    pub(super) fn vary(
        &self,
        source: &mut Source,
        text: &str,
        constants: (&[Arc<str>], &[i64]),
    ) -> String {
        let (mut lines, mut ended) = lines(text);
        if lines.is_empty() {
            lines = self.block(source, GROWTH);
        }
        let at = source.below(lines.len());
        {
            match source.below(32) {
                0..8 => lines[at] = self.other_word(source, &lines[at], constants.0),
                8..16 => {
                    // Not every line has a number.
                    let at = (0..4)
                        .map(|_| source.below(lines.len()))
                        .find(|&at| !numbers(&lines[at]).is_empty())
                        .unwrap_or(at);
                    lines[at] = self.other_number(source, &lines[at], constants.1);
                }
                16..18 => {
                    let end = lines.len().min(at + 1 + source.below(3));
                    lines.drain(at..end);
                }
                18..20 => {
                    let line = lines[at].clone();
                    let to = if source.below(2) == 0 {
                        at
                    } else {
                        source.below(lines.len() + 1)
                    };
                    lines.insert(to, line);
                }
                20 => {
                    let other = source.below(lines.len());
                    lines.swap(at, other);
                }
                21 => {
                    let line = lines.remove(at);
                    let to = source.below(lines.len() + 1);
                    lines.insert(to, line);
                }
                22..25 => {
                    let block = self.block(source, 3);
                    let to = source.below(lines.len() + 1);
                    lines.splice(to..to, block);
                }
                25..27 => {
                    // The start of this text and the end of another one.
                    let other = &self.texts[source.below(self.texts.len())];
                    lines.truncate(at + 1);
                    lines.extend_from_slice(&other[source.below(other.len())..]);
                }
                27 | 28 => {
                    // A series: the same line with one place changed each time.
                    let line = lines[at].clone();
                    let fine = source.below(2) == 1;
                    let count = words(&line, fine).len();
                    if count > 0 {
                        let place = source.below(count);
                        let known = &self.words[usize::from(fine)];
                        let added: Vec<_> = (0..1 + source.below(6))
                            .map(|_| self.word_at(source, &line, (fine, place), known, &[]))
                            .collect();
                        lines.splice(at + 1..at + 1, added);
                    }
                }
                29 | 30 if joined(&lines, false).len() < LONGEST_TEXT => {
                    let count = 2 + source.below(GROWTH);
                    let own = lines.clone();
                    let from = lines.len();
                    while lines.len() < from + count {
                        let mut block = if source.below(2) == 0 {
                            self.block(source, 6)
                        } else {
                            some(source, &own, 6)
                        };
                        for line in &mut block {
                            match source.below(4) {
                                0 => *line = self.other_word(source, line, constants.0),
                                1 => *line = self.other_number(source, line, constants.1),
                                _ => {}
                            }
                        }
                        lines.append(&mut block);
                    }
                }
                _ => self.damage(source, &mut lines, at, &mut ended),
            }
        }
        joined(&lines, ended)
    }

    /// Make numbers grow again that do so in the given texts.
    pub(super) fn repair(&self, source: &mut Source, text: &str) -> String {
        let (mut lines, ended) = lines(text);
        order::repair(&self.orders, source, &mut lines);
        joined(&lines, ended)
    }

    /// Lines that follow each other in one of the given texts.
    fn block(&self, source: &mut Source, most: usize) -> Vec<String> {
        let text = source.below(self.texts.len());
        some(source, &self.texts[text], most)
    }

    fn other_word(&self, source: &mut Source, line: &str, constants: &[Arc<str>]) -> String {
        let fine = source.below(2) == 1;
        let count = words(line, fine).len();
        if count == 0 {
            return line.to_owned();
        }
        let place = source.below(count);
        let known = &self.words[usize::from(fine)];
        self.word_at(source, line, (fine, place), known, constants)
    }

    fn word_at(
        &self,
        source: &mut Source,
        line: &str,
        (fine, i): (bool, usize),
        known: &Words,
        constants: &[Arc<str>],
    ) -> String {
        let places = words(line, fine);
        let first = line[places[0].clone()].to_owned();
        let word = match source.below(8) {
            0..4 => known.by_command.get(&(first, i)),
            4..6 => known.by_position.get(&i),
            6 if !constants.is_empty() => {
                return with(line, &places[i], &source.pick(constants));
            }
            _ => None,
        };
        let word = word.unwrap_or(&known.all);
        if word.is_empty() {
            return line.to_owned();
        }
        with(line, &places[i], &source.pick(word))
    }

    fn other_number(&self, source: &mut Source, line: &str, constants: &[i64]) -> String {
        let places = numbers(line);
        if places.is_empty() {
            return line.to_owned();
        }
        let place = source.pick(&places);
        let digits = &line[place.clone()];
        let Ok(old) = digits.parse::<i64>() else {
            return with(line, &place, "1");
        };
        let new = match source.below(16) {
            0..3 => old.saturating_add(1),
            3..6 => old.saturating_sub(1),
            6 => 0,
            7 => old.saturating_mul(2),
            8..11 if !self.numbers.is_empty() => {
                return with(line, &place, &source.pick(&self.numbers));
            }
            11..15 if !constants.is_empty() => {
                let near = source.between(-1, 2);
                source.pick(constants).saturating_add(near)
            }
            // Not near 2^63: every sum would overflow, and hide other mistakes.
            15 => source.pick(&[-old, old.saturating_mul(100)]),
            _ => source.between(0, old.saturating_mul(2).clamp(9, i64::MAX - 1) + 1),
        };
        let width = digits.len();
        let text = if self.padded.contains(&width) && source.below(8) > 0 {
            format!("{new:0width$}")
        } else {
            new.to_string()
        };
        with(line, &place, &text)
    }

    /// What a tool must refuse, or read with care.
    fn damage(&self, source: &mut Source, lines: &mut Vec<String>, at: usize, ended: &mut bool) {
        let places = words(&lines[at], source.below(2) == 1);
        let kind = source.below(8);
        if kind == 0 {
            *ended = !*ended;
        } else if kind == 1 || places.is_empty() {
            lines.insert(at, String::new());
        } else {
            let place = source.pick(&places);
            let word = lines[at][place.clone()].to_owned();
            let new = match kind {
                2 => String::new(),
                3 => format!("{word} "),
                4 => format!(" {word}"),
                5 => format!("{word}{}", source.pick(&['x', '.', '-', '0', 'é', '\t'])),
                6 if !self.words[0].all.is_empty() => {
                    format!("{word} {}", source.pick(&self.words[0].all))
                }
                _ => format!("{word} {word}"),
            };
            lines[at] = with(&lines[at], &place, &new);
        }
    }
}

fn some(source: &mut Source, lines: &[String], most: usize) -> Vec<String> {
    let from = source.below(lines.len());
    let count = 1 + source.below(most.min(lines.len() - from));
    lines[from..from + count].to_vec()
}

/// Texts to try in place of `text`: with fewer lines, then with fewer words,
/// then with smaller numbers. No chain of them goes on for ever.
pub(super) fn simpler(material: &Material, text: &str) -> Vec<String> {
    let (lines, ended) = lines(text);
    let mut found = vec![];
    if material.ended && !ended && !lines.is_empty() {
        found.push(joined(&lines, true));
    }
    if lines.len() > 1 {
        found.extend(
            shorter(&lines)
                .into_iter()
                .map(|lines| joined(&lines, ended)),
        );
    }
    let mut change = |i: usize, line: String| {
        let mut lines = lines.clone();
        lines[i] = line;
        found.push(joined(&lines, ended));
    };
    for (i, line) in lines.iter().enumerate() {
        let places = words(line, false);
        for (at, place) in places.iter().enumerate() {
            // The space beside a word goes with it.
            let cut = match (places.get(at + 1), at.checked_sub(1)) {
                (Some(next), _) => place.start..next.start,
                (None, Some(before)) => places[before].end..place.end,
                (None, None) => 0..line.len(),
            };
            change(i, with(line, &cut, ""));
        }
        let plain: Vec<_> = line.split_whitespace().collect();
        let plain = plain.join(" ");
        if plain.len() < line.len() {
            change(i, plain);
        }
    }
    for (i, line) in lines.iter().enumerate() {
        for place in numbers(line) {
            let digits = &line[place.clone()];
            let width = if digits.starts_with('0') {
                digits.len()
            } else {
                0
            };
            let Ok(old) = digits.parse::<i64>() else {
                change(i, with(line, &place, "1"));
                continue;
            };
            let closer = (1..63).map(|k| old - old / (1 << k));
            let closer = closer.take_while(|&n| n != old);
            let mut tried = BTreeSet::new();
            for new in [0, 1].into_iter().chain(closer).chain([old - 1]) {
                if (0..old).contains(&new) && tried.insert(new) {
                    change(i, with(line, &place, &format!("{new:0width$}")));
                }
            }
        }
    }
    // Numbers often matter only by being equal, or by their difference.
    found.extend(lowered(&lines).iter().map(|lines| joined(lines, ended)));
    // Names in a line of several words are easier to read whole.
    if let [line] = lines.as_slice()
        && words(line, false).len() < 2
    {
        let runes: Vec<char> = line.chars().collect();
        found.extend(shorter(&runes).map(|runes| joined(&[String::from_iter(runes)], ended)));
    }
    found.retain(|other| other != text);
    found
}

/// The lines with some numbers above zero lowered by the same amount: all of
/// them, those that are equal, or two if there are few.
fn lowered(lines: &[String]) -> Vec<Vec<String>> {
    let mut found = vec![];
    let mut places = vec![];
    for (i, line) in lines.iter().enumerate() {
        for place in numbers(line) {
            if let Ok(n @ 1..) = line[place.clone()].parse::<i64>() {
                places.push((i, place, n));
            }
        }
    }
    let mut lower = |chosen: &[usize]| {
        let Some(least) = chosen.iter().map(|&at| places[at].2).min() else {
            return;
        };
        let amounts = [least - 1].into_iter().chain((0..63).map(|k| least >> k));
        for by in amounts.filter(|&by| by > 0) {
            let mut lines = lines.to_vec();
            // From the end, so that the earlier places stay where they are.
            for &at in chosen.iter().rev() {
                let (i, place, n) = &places[at];
                let digits = &lines[*i][place.clone()];
                let width = if digits.starts_with('0') {
                    digits.len()
                } else {
                    0
                };
                lines[*i] = with(&lines[*i], place, &format!("{:0width$}", n - by));
            }
            found.push(lines);
        }
    };
    let all: Vec<_> = (0..places.len()).collect();
    if all.len() > 1 {
        lower(&all);
    }
    let values: BTreeSet<_> = places.iter().map(|(_, _, n)| *n).collect();
    for value in values {
        let equal: Vec<_> = all
            .iter()
            .copied()
            .filter(|&at| places[at].2 == value)
            .collect();
        if equal.len() > 1 {
            lower(&equal);
        }
    }
    if (3..=PAIRED).contains(&all.len()) {
        for a in 0..all.len() {
            for b in a + 1..all.len() {
                lower(&[a, b]);
            }
        }
    }
    found
}
