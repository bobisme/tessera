// How a program reads arrays and numbers. Its input is a JSON list with one
// item for each argument, or, if every argument is a number or an array of
// numbers, only the numbers: `1 2 3` or `[[1,2,3]]`. Shared by the interpreter,
// generated programs and the native launcher, so the backend that a body
// selects makes no difference.
//
// `inputs` holds the axes of every argument: a length, a name, a product such
// as `a*b`, or `_`. A number has none.

use std::collections::BTreeMap;

/// The lengths that the names of a signature have.
pub type Lengths = BTreeMap<String, usize>;

/// Why a number of cells does not give every length.
pub enum LengthError {
    Message(String),
    Count { observed: usize, expected: usize },
}

impl std::fmt::Display for LengthError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Message(message) => f.write_str(message),
            Self::Count { observed, expected } => {
                write!(f, "expected {expected} elements, got {observed}")
            }
        }
    }
}

const OVERFLOW: &str = "array element count overflow";
const NOT_A_LIST: &str = "expected a JSON argument array";
const NOT_AN_ARRAY: &str = "expected a JSON array for a dense axis";

fn length(factor: &str, lengths: &Lengths) -> Option<usize> {
    factor.parse().ok().or_else(|| lengths.get(factor).copied())
}

/// The lengths in `--dims m=2,n=3`.
pub fn named_lengths(inputs: &[&[&str]], dims: &str) -> Result<Lengths, String> {
    let mut lengths = Lengths::new();
    if dims.is_empty() {
        return Ok(lengths);
    }
    for pair in dims.split(',') {
        let (name, value) = pair.split_once('=').ok_or("expected --dims m=2,n=3")?;
        if name == "_"
            || name.parse::<usize>().is_ok()
            || !inputs
                .iter()
                .flat_map(|axes| axes.iter())
                .any(|axis| axis.split('*').any(|factor| factor == name))
        {
            return Err(format!("unknown dimension {name}"));
        }
        let value = value
            .parse()
            .map_err(|_| format!("invalid dimension {name}"))?;
        if lengths.insert(name.to_owned(), value).is_some() {
            return Err(format!("duplicate dimension {name}"));
        }
    }
    Ok(lengths)
}

/// Total input size is a sum of products. Solve for one remaining symbol when
/// this equation is linear with a unique natural solution.
pub fn bind_lengths<E: From<LengthError>>(
    inputs: &[&[&str]],
    count: usize,
    mut lengths: Lengths,
    volume: impl Fn(&[usize]) -> Result<usize, E>,
) -> Result<Lengths, E> {
    let refuse = |message: String| E::from(LengthError::Message(message));
    // `volume` need not limit the cells of one argument, let alone of all.
    let add = |sum: usize, cells| {
        sum.checked_add(cells)
            .ok_or_else(|| refuse(OVERFLOW.into()))
    };
    let mut missing = None;
    let (mut fixed, mut coeff) = (0usize, 0usize);
    for axes in inputs {
        let mut variable = false;
        let mut known = vec![];
        for axis in *axes {
            let mut factors = vec![];
            for factor in axis.split('*') {
                if let Some(length) = length(factor, &lengths) {
                    factors.push(length);
                } else {
                    // Every `_` is a length of its own.
                    if variable || missing.is_some_and(|m| m != factor || m == "_") {
                        let unnamed = inputs.iter().any(|axes| axes.contains(&"_"));
                        return Err(refuse(if unnamed {
                            "ambiguous shape: write the arguments as a JSON list".into()
                        } else {
                            "ambiguous shape: supply --dims name=value,...".into()
                        }));
                    }
                    missing = Some(factor);
                    variable = true;
                }
            }
            known.push(volume(&factors)?);
        }
        let cells = volume(&known)?;
        if variable {
            coeff = add(coeff, cells)?;
        } else {
            fixed = add(fixed, cells)?;
        }
    }
    if let Some(name) = missing {
        if coeff == 0 {
            return Err(refuse(if name == "_" {
                "ambiguous empty shape: write the arguments as a JSON list".into()
            } else {
                format!("ambiguous empty shape: supply --dims {name}=...")
            }));
        }
        if count < fixed || !(count - fixed).is_multiple_of(coeff) {
            return Err(refuse(format!(
                "input length {count} cannot satisfy dimension {name}"
            )));
        }
        lengths.insert(name.to_owned(), (count - fixed) / coeff);
    }
    let mut expected = 0;
    for axes in inputs {
        expected = add(expected, volume(&shape(axes, &lengths, &volume)?)?)?;
    }
    if count != expected {
        return Err(LengthError::Count {
            observed: count,
            expected,
        }
        .into());
    }
    Ok(lengths)
}

fn shape<E: From<LengthError>>(
    axes: &[&str],
    lengths: &Lengths,
    volume: impl Fn(&[usize]) -> Result<usize, E>,
) -> Result<Vec<usize>, E> {
    axes.iter()
        .map(|axis| {
            let factors = axis
                .split('*')
                .map(|factor| {
                    length(factor, lengths).ok_or_else(|| {
                        E::from(LengthError::Message(format!("unbound dimension {factor}")))
                    })
                })
                .collect::<Result<Vec<_>, _>>()?;
            volume(&factors)
        })
        .collect()
}

/// Whether the input is a list. No number starts with a bracket.
fn is_list(raw: &str) -> bool {
    raw.trim_start().starts_with('[')
}

/// Where the JSON number that starts here ends.
fn number_end(raw: &[u8], mut at: usize) -> Option<usize> {
    let digits = |mut at: usize| {
        let start = at;
        while raw.get(at).is_some_and(u8::is_ascii_digit) {
            at += 1;
        }
        (at > start).then_some(at)
    };
    if raw.get(at) == Some(&b'-') {
        at += 1;
    }
    let whole = digits(at)?;
    if raw[at] == b'0' && whole > at + 1 {
        return None;
    }
    at = whole;
    if raw.get(at) == Some(&b'.') {
        at = digits(at + 1)?;
    }
    if matches!(raw.get(at), Some(b'e' | b'E')) {
        at += 1;
        if matches!(raw.get(at), Some(b'+' | b'-')) {
            at += 1;
        }
        at = digits(at)?;
    }
    Some(at)
}

fn json_number(word: &str) -> bool {
    number_end(word.as_bytes(), 0) == Some(word.len())
}

/// Reads a JSON list of arrays and numbers, one item after another.
struct List<'a> {
    raw: &'a str,
    at: usize,
}

impl<'a> List<'a> {
    fn peek(&mut self) -> Option<u8> {
        loop {
            match *self.raw.as_bytes().get(self.at)? {
                b' ' | b'\n' | b'\r' | b'\t' => self.at += 1,
                byte if byte > b' ' && byte.is_ascii() => return Some(byte),
                byte => match self.raw[self.at..].chars().next() {
                    Some(space) if space.is_whitespace() => self.at += space.len_utf8(),
                    _ => return Some(byte),
                },
            }
        }
    }

    fn eat(&mut self, byte: u8) -> bool {
        let found = self.peek() == Some(byte);
        self.at += usize::from(found);
        found
    }

    /// The text up to the next space, comma or bracket.
    fn word(&mut self) -> &'a str {
        self.peek();
        let rest = &self.raw[self.at..];
        let end = rest
            .find(|c: char| c.is_whitespace() || matches!(c, ',' | '[' | ']'))
            .unwrap_or(rest.len());
        self.at += end;
        &rest[..end]
    }

    /// Read every item after an opening bracket, and count them.
    fn items(
        &mut self,
        mut item: impl FnMut(&mut Self, usize) -> Result<(), String>,
    ) -> Result<usize, String> {
        let mut count = 0;
        if self.eat(b']') {
            return Ok(count);
        }
        loop {
            item(self, count)?;
            count += 1;
            if self.eat(b']') {
                return Ok(count);
            }
            if !self.eat(b',') {
                return Err(NOT_A_LIST.into());
            }
        }
    }
}

/// How many arguments a list has, whatever they are.
fn arguments(raw: &str) -> Option<usize> {
    let (mut depth, mut commas, mut empty) = (0usize, 0, true);
    let (mut quoted, mut escaped) = (false, false);
    for byte in raw.trim().bytes() {
        if quoted {
            quoted = escaped || byte != b'"';
            escaped = !escaped && byte == b'\\';
            continue;
        }
        if depth == 1 && byte != b']' && !byte.is_ascii_whitespace() {
            empty = false;
        }
        match byte {
            b'"' => quoted = true,
            b'[' | b'{' => depth += 1,
            b']' | b'}' => depth = depth.checked_sub(1)?,
            b',' if depth == 1 => commas += 1,
            _ => {}
        }
    }
    (depth == 0 && !quoted).then_some(if empty { 0 } else { commas + 1 })
}

fn wrong_count(expected: usize, actual: usize) -> String {
    format!("expected {expected} scalar arguments, got {actual}")
}

/// Refuse `[1,2,3]` for one vector, which would be three arguments, and the
/// like for one array of more axes.
fn check_brackets(raw: &str, inputs: &[&[&str]]) -> Result<(), String> {
    let [axes] = inputs else { return Ok(()) };
    let mut list = List { raw, at: 0 };
    let mut depth = 0;
    while depth <= axes.len() && list.eat(b'[') {
        depth += 1;
    }
    let number = matches!(list.peek(), Some(b'0'..=b'9' | b'-' | b'+' | b'.'));
    if depth == 0 || depth > axes.len() || !number {
        return Ok(());
    }
    let found = arguments(raw).ok_or(NOT_A_LIST)?;
    let why = if found == 1 {
        format!("argument 1: {NOT_AN_ARRAY}")
    } else {
        wrong_count(1, found)
    };
    let write = match axes.len() {
        1 => "one vector as [[1,2,3]]",
        2 => "one matrix as [[[1,2],[3,4]]]",
        _ => "one array in brackets of its own",
    };
    Err(format!(
        "{why}; the list has one item for each argument, so write {write}"
    ))
}

/// The words of a list that has only numbers, Bool and (), or `None` if the
/// input is no list.
pub fn list_words(raw: &str) -> Option<Result<Vec<&str>, String>> {
    if !is_list(raw) {
        return None;
    }
    let mut words = Vec::new();
    let mut list = List { raw, at: 0 };
    list.eat(b'[');
    let read = list.items(|list, at| {
        let word = list.word();
        words.push(match word {
            "null" => "()",
            "true" | "false" => word,
            _ if json_number(word) => word,
            _ => return Err(format!("argument {}: expected a number or Bool", at + 1)),
        });
        Ok(())
    });
    Some(match read {
        Ok(_) if list.peek().is_none() => Ok(words),
        Ok(_) => Err(NOT_A_LIST.into()),
        Err(why) => Err(match arguments(raw) {
            Some(_) => why,
            None => NOT_A_LIST.into(),
        }),
    })
}

/// The cells of a list, separated by spaces, and `--dims` with every length
/// that the list shows. `None` if the input is no list, which is read as cells.
///
/// The lengths are compared here, because the total number of cells can be
/// right for lists that are split in the wrong place.
pub fn list_cells(
    raw: &str,
    inputs: &[&[&str]],
    dims: &str,
) -> Option<Result<(String, String), String>> {
    is_list(raw).then(|| read_cells(raw, inputs, dims))
}

fn read_cells(raw: &str, inputs: &[&[&str]], dims: &str) -> Result<(String, String), String> {
    check_brackets(raw, inputs)?;
    let mut lengths = named_lengths(inputs, dims)?;
    // One vector has always been read like plain numbers: `[[+1, .5]]`.
    let vector = matches!(inputs, [[_]]);
    let mut shapes: Vec<Vec<Option<usize>>> = inputs
        .iter()
        .map(|axes| {
            let fixed = |axis: &&str| axis.parse().ok().filter(|_| !vector);
            axes.iter().map(fixed).collect()
        })
        .collect();
    let mut cells = String::with_capacity(raw.len());
    let mut list = List { raw, at: 0 };
    list.eat(b'[');
    let read = list.items(|list, at| {
        let Some(shape) = shapes.get_mut(at) else {
            return Err(String::new()); // Counted below.
        };
        read_array(list, shape, vector, &mut cells).map_err(|why| {
            if why == NOT_A_LIST {
                why
            } else {
                format!("argument {}: {why}", at + 1)
            }
        })
    });
    let trailing = list.peek().is_some();
    if read != Ok(inputs.len()) || trailing {
        let found = arguments(raw).ok_or(NOT_A_LIST)?;
        if found != inputs.len() {
            return Err(wrong_count(inputs.len(), found));
        }
        read?;
        return Err(NOT_A_LIST.into());
    }
    compare_lengths(inputs, &shapes, &mut lengths)?;
    let dims: Vec<_> = lengths
        .iter()
        .map(|(name, length)| format!("{name}={length}"))
        .collect();
    Ok((cells, dims.join(",")))
}

/// Append the cells of one array, whose axes are `shape`.
fn read_array(
    list: &mut List<'_>,
    shape: &mut [Option<usize>],
    vector: bool,
    cells: &mut String,
) -> Result<(), String> {
    let Some((axis, inner)) = shape.split_first_mut() else {
        let word = list.word();
        if !json_number(word) && !(vector && word.parse::<f64>().is_ok()) {
            return Err(match word {
                "" if list.peek() != Some(b'[') => NOT_A_LIST.into(),
                "" => "expected a number, got an array".into(),
                word => format!("expected a number, got {word}"),
            });
        }
        cells.push_str(word);
        cells.push(' ');
        return Ok(());
    };
    if !list.eat(b'[') {
        return Err(NOT_AN_ARRAY.into());
    }
    let actual = if inner.is_empty() {
        list.items(|list, _| {
            list.peek();
            let start = list.at;
            if let Some(end) = number_end(list.raw.as_bytes(), start)
                && matches!(list.raw.as_bytes().get(end), Some(b',' | b']'))
            {
                list.at = end;
                cells.push_str(&list.raw[start..end]);
                cells.push(' ');
                return Ok(());
            }
            read_array(list, inner, vector, cells)
        })?
    } else {
        list.items(|list, _| read_array(list, inner, vector, cells))?
    };
    match *axis {
        Some(expected) if expected != actual => Err(format!(
            "array extent {actual} does not match expected {expected}"
        )),
        _ => {
            *axis = Some(actual);
            Ok(())
        }
    }
}

/// Give every name the length that the arguments show, or refuse arguments
/// that disagree. Axes below an empty one show nothing.
fn compare_lengths(
    inputs: &[&[&str]],
    shapes: &[Vec<Option<usize>>],
    lengths: &mut Lengths,
) -> Result<(), String> {
    let mut origins: BTreeMap<String, String> = lengths
        .keys()
        .map(|name| (name.clone(), "--dims".into()))
        .collect();
    let mut products = Vec::new();
    for (argument, (axes, shape)) in inputs.iter().zip(shapes).enumerate() {
        for (at, (axis, actual)) in axes.iter().zip(shape).enumerate() {
            let Some(actual) = *actual else { break };
            let here = format!("argument {} axis {at}", argument + 1);
            if axis.contains('*') {
                products.push((*axis, actual, here));
            } else if *axis != "_" && axis.parse::<usize>().is_err() {
                let expected = *lengths.entry((*axis).to_owned()).or_insert(actual);
                if expected != actual {
                    return Err(format!(
                        "Nat '{axis}' from {} is {expected}, but {here} has {actual}",
                        origins[*axis]
                    ));
                }
                origins.entry((*axis).to_owned()).or_insert(here);
            }
        }
    }
    // One product can give the length that another one needs.
    loop {
        let before = lengths.len();
        for (axis, actual, here) in &products {
            let mut unknown = Vec::new();
            let mut known = 1usize;
            for factor in axis.split('*') {
                match length(factor, lengths) {
                    Some(length) => known = known.saturating_mul(length),
                    None => unknown.push(factor),
                }
            }
            let fits = match unknown[..] {
                [] => known == *actual,
                [name] if known != 0 && actual.is_multiple_of(known) => {
                    lengths.insert(name.to_owned(), actual / known);
                    true
                }
                // Another argument or --dims has to give the rest.
                _ => known == 0 && *actual == 0 || unknown.len() > 1,
            };
            if !fits {
                return Err(format!("{here} has {actual}, which is not {axis}"));
            }
        }
        if lengths.len() == before {
            return Ok(());
        }
    }
}

fn no_number(word: &str) -> String {
    format!("expected numbers or a JSON argument array, got '{word}'")
}

/// Append a word as JSON writes that number.
fn push_number(word: &str, whole: bool, list: &mut String) -> Result<(), String> {
    if json_number(word) && !(whole && word == "-0") {
        list.push_str(word);
    } else if let Some(n) = whole.then(|| word.parse::<i64>().ok()).flatten() {
        list.push_str(&n.to_string());
    } else {
        let n = word.parse::<f64>().map_err(|_| no_number(word))?;
        if whole {
            return Err(format!("expected a whole number, got {word}"));
        }
        if !n.is_finite() {
            return Err(format!("expected a finite number, got {word}"));
        }
        list.push_str(&format!("{n:?}"));
    }
    Ok(())
}

/// The cells of one array. Refuses what `element_count` in src/array_view.rs
/// refuses, in its words. An empty array counts the rows that a list needs.
fn cell_count(axes: &[usize]) -> Result<usize, LengthError> {
    let refuse = |why: &str| LengthError::Message(why.into());
    let mut count = 1usize;
    for &axis in axes {
        count = count
            .checked_mul(axis.max(1))
            .ok_or_else(|| refuse(OVERFLOW))?;
        if count > 16_777_216 {
            return Err(refuse("array exceeds element limit"));
        }
    }
    Ok(if axes.contains(&0) { 0 } else { count })
}

/// Refuse a number of cells that is not what `--dims` says. A caller that
/// computes with the lengths binds them itself.
pub fn check_dims(count: usize, inputs: &[&[&str]], dims: &str) -> Result<(), String> {
    if dims.is_empty() {
        return Ok(());
    }
    // A vector alone has no limit without `--dims`, so it has none with it.
    let cells = |axes: &[usize]| {
        let count = axes.iter().try_fold(1usize, |n, &axis| n.checked_mul(axis));
        count.ok_or_else(|| LengthError::Message(OVERFLOW.into()))
    };
    bind_lengths(inputs, count, named_lengths(inputs, dims)?, cells)
        .map(drop)
        .map_err(|error| error.to_string())
}

/// Plain numbers as a list, and every length that is known before the list is
/// read. The first is `None` if the input is a list. `whole` says which
/// arguments hold integers.
pub fn plain_list(
    raw: &str,
    inputs: &[&[&str]],
    whole: &[bool],
    dims: &str,
) -> Result<(Option<String>, Lengths), String> {
    if is_list(raw) {
        check_brackets(raw, inputs)?;
        return Ok((None, named_lengths(inputs, dims)?));
    }
    let lengths = named_lengths(inputs, dims)?;
    let failed = |at: usize| move |why: String| format!("argument {}: {why}", at + 1);
    if let ([[_]], [whole], "") = (inputs, whole, dims) {
        let mut list = String::with_capacity(raw.len() + 4);
        list.push_str("[[");
        for (at, word) in raw.split_whitespace().enumerate() {
            if at != 0 {
                list.push(',');
            }
            push_number(word, *whole, &mut list).map_err(|why| {
                if word.parse::<f64>().is_err() {
                    no_number(word)
                } else {
                    failed(0)(why)
                }
            })?;
        }
        list.push_str("]]");
        return Ok((Some(list), lengths));
    }
    let words: Vec<_> = raw.split_whitespace().collect();
    if let Some(word) = words.iter().find(|word| word.parse::<f64>().is_err()) {
        return Err(no_number(word));
    }
    let refuse = |error: LengthError| error.to_string();
    let lengths = bind_lengths(inputs, words.len(), lengths, cell_count).map_err(refuse)?;
    let mut words = words.into_iter();
    let mut list = String::from("[");
    for (at, (axes, whole)) in inputs.iter().zip(whole).enumerate() {
        if at != 0 {
            list.push(',');
        }
        let shape = shape(axes, &lengths, cell_count).map_err(refuse)?;
        push_array(&shape, *whole, &mut words, &mut list).map_err(failed(at))?;
    }
    list.push(']');
    Ok((Some(list), lengths))
}

fn push_array<'a>(
    shape: &[usize],
    whole: bool,
    words: &mut impl Iterator<Item = &'a str>,
    list: &mut String,
) -> Result<(), String> {
    let Some((&length, inner)) = shape.split_first() else {
        let word = words.next().expect("counted cells");
        return push_number(word, whole, list);
    };
    list.push('[');
    for at in 0..length {
        if at != 0 {
            list.push(',');
        }
        push_array(inner, whole, words, list)?;
    }
    list.push(']');
    Ok(())
}
