//! A straightforward Rust version of `examples/packages/tstat`, as a baseline
//! for its native builds. It reads the same files under the same rules and
//! limits, and prints the same tables and messages. It uses only the standard
//! library, reads the file in the same 64 KiB chunks and holds one row at a
//! time, besides the measurements.
//!
//!     tstat summary FILE --by COLUMN --value COLUMN
//!     tstat compare BEFORE AFTER --by COLUMN --value COLUMN
use std::{
    collections::{BTreeMap, HashMap},
    fmt::Write as _,
    fs::File,
    io::{Read, Write as _},
    process::ExitCode,
};

const USAGE: &str = "usage: tstat summary FILE --by COLUMN --value COLUMN, or tstat compare BEFORE AFTER --by COLUMN --value COLUMN";
const CHUNK: usize = 65_536;
const MAX_FIELD: usize = 1 << 20;
const MAX_ROW: usize = 4 << 20;
const MAX_INPUT: usize = 1 << 30;
const UNFINISHED: &str = "a quoted field never ends";
const TOO_LONG: &str = "a field, a row or the file is too long";

struct Options {
    files: Vec<String>,
    by: String,
    value: String,
}

fn main() -> ExitCode {
    let words = std::env::args().skip(1).collect();
    match run(words) {
        Ok(output) => match std::io::stdout().write_all(output.as_bytes()) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("cannot write the result: {error}");
                ExitCode::FAILURE
            }
        },
        Err(message) => {
            eprintln!("{message}");
            ExitCode::FAILURE
        }
    }
}

fn run(words: Vec<String>) -> Result<String, String> {
    let mut words = words.into_iter();
    let command = words.next().ok_or(USAGE)?;
    let options = parse(words)?;
    match (command.as_str(), &options.files[..]) {
        ("summary", [file]) => summary(read(file, &options)?),
        ("compare", [before, after]) => {
            let before = read(before, &options)?;
            let after = read(after, &options)?;
            Ok(compare(before, after))
        }
        _ => Err(USAGE.into()),
    }
}

fn parse(mut words: impl Iterator<Item = String>) -> Result<Options, String> {
    let (mut files, mut by, mut value) = (vec![], None, None);
    while let Some(word) = words.next() {
        let option = match word.as_str() {
            "--by" => &mut by,
            "--value" => &mut value,
            _ if word.starts_with("--") => return Err(format!("unknown option {word}")),
            _ => {
                files.push(word);
                continue;
            }
        };
        let column = words.next();
        *option = Some(column.ok_or_else(|| format!("{word} needs a column name"))?);
    }
    match (by, value) {
        (Some(by), Some(value)) => Ok(Options { files, by, value }),
        _ => Err(USAGE.into()),
    }
}

type Groups = HashMap<String, Vec<f64>>;

struct Table<'a> {
    path: &'a str,
    options: &'a Options,
    /// Rows so far; the header is row 0.
    row: usize,
    header: Vec<String>,
    by: usize,
    value: usize,
    groups: Groups,
}

/// Read a table and collect the values of each group.
fn read(path: &str, options: &Options) -> Result<Groups, String> {
    let failed = |error| format!("{path}: cannot read the file: {error}");
    let mut file = File::open(path).map_err(failed)?;
    let mut table = Table {
        path,
        options,
        row: 0,
        header: vec![],
        by: 0,
        value: 0,
        groups: Groups::new(),
    };
    // The unfinished row, then room for the next chunk.
    let mut buffer: Vec<u8> = Vec::new();
    let mut fields = Fields::default();
    // Where the buffer starts in the file, and how far it has been searched
    // for the end of the row.
    let (mut offset, mut searched) = (0, 0);
    let mut quoted = false;
    loop {
        let end = buffer.len();
        buffer.resize(end + CHUNK, 0);
        let count = file.read(&mut buffer[end..]).map_err(failed)?;
        buffer.truncate(end + count);
        if offset + buffer.len() > MAX_INPUT {
            return Err(table.problem(None, TOO_LONG));
        }
        let mut start = 0;
        while let Some(at) = row_end(&buffer[searched..], &mut quoted) {
            let row = &buffer[start..searched + at];
            table.add(row, offset + start, &mut fields)?;
            searched += at + 1;
            start = searched;
        }
        if count == 0 {
            // A row with an open quote is always an error, which `add` names.
            if quoted || start < buffer.len() {
                table.add(&buffer[start..], offset + start, &mut fields)?;
            }
            break;
        }
        buffer.drain(..start);
        offset += start;
        searched = buffer.len();
        if searched > MAX_ROW {
            return Err(table.problem(None, TOO_LONG));
        }
    }
    match table.row {
        0 => Err(table.problem(None, "the file is empty")),
        1 => Err(format!("{path}: no rows after the header")),
        _ => Ok(table.groups),
    }
}

/// The next newline outside quotes. `quoted` carries over between chunks.
fn row_end(bytes: &[u8], quoted: &mut bool) -> Option<usize> {
    for (at, &byte) in bytes.iter().enumerate() {
        match byte {
            b'"' => *quoted = !*quoted,
            b'\n' if !*quoted => return Some(at),
            _ => {}
        }
    }
    None
}

/// The fields of one row, end to end, and where each of them ends.
#[derive(Default)]
struct Fields {
    text: String,
    ends: Vec<usize>,
}

impl Fields {
    fn get(&self, index: usize) -> &str {
        let start = index.checked_sub(1).map_or(0, |before| self.ends[before]);
        &self.text[start..self.ends[index]]
    }

    /// Split a row. An error has the index of its field.
    fn split(&mut self, row: &str) -> Result<(), (usize, &'static str)> {
        self.text.clear();
        self.ends.clear();
        let mut rest = row;
        loop {
            let start = self.text.len();
            let failed = |fields: &Self, reason| Err((fields.ends.len(), reason));
            let after = if let Some(mut body) = rest.strip_prefix('"') {
                loop {
                    let Some(at) = body.find('"') else {
                        return failed(self, UNFINISHED);
                    };
                    self.text.push_str(&body[..at]);
                    body = &body[at + 1..];
                    match body.strip_prefix('"') {
                        Some(next) => {
                            self.text.push('"');
                            body = next;
                        }
                        None => break body,
                    }
                }
            } else {
                let end = rest.find([',', '"']).unwrap_or(rest.len());
                self.text.push_str(&rest[..end]);
                &rest[end..]
            };
            if self.text.len() - start > MAX_FIELD {
                return failed(self, TOO_LONG);
            }
            match after.as_bytes().first() {
                None | Some(b',') => self.ends.push(self.text.len()),
                Some(_) if rest.starts_with('"') => {
                    return failed(self, "text follows a closing quote");
                }
                Some(_) => return failed(self, "a quote is only allowed in a quoted field"),
            }
            match after.strip_prefix(',') {
                Some(next) => rest = next,
                None => return Ok(()),
            }
        }
    }
}

impl Table<'_> {
    fn problem(&self, column: Option<&str>, reason: &str) -> String {
        let path = self.path;
        match (column, self.row) {
            (None, 0) => format!("{path}: {reason}"),
            (None, row) => format!("{path}, row {row}: {reason}"),
            (Some(column), 0) => format!("{path}: {reason}: {column}"),
            (Some(column), row) => format!("{path}, row {row}, column {column}: {reason}"),
        }
    }

    /// Add one row, which starts at this byte of the file.
    fn add(&mut self, row: &[u8], offset: usize, fields: &mut Fields) -> Result<(), String> {
        let text = std::str::from_utf8(row).map_err(|error| {
            let at = offset + error.valid_up_to();
            self.problem(None, &format!("invalid UTF-8 at byte {at}"))
        })?;
        if row.len() > MAX_ROW {
            return Err(self.problem(None, TOO_LONG));
        }
        let text = match text.strip_prefix('\u{feff}') {
            Some(rest) if self.row == 0 => rest,
            _ => text,
        };
        let text = text.strip_suffix('\r').unwrap_or(text);
        fields.split(text).map_err(|(field, reason)| {
            let column = self.header.get(field).filter(|_| reason != UNFINISHED);
            self.problem(column.map(String::as_str), reason)
        })?;
        if self.row == 0 {
            self.begin(fields)?;
        } else {
            self.measure(fields)?;
        }
        self.row += 1;
        Ok(())
    }

    fn begin(&mut self, fields: &Fields) -> Result<(), String> {
        for index in 0..fields.ends.len() {
            let name = fields.get(index);
            if self.header.iter().any(|seen| seen == name) {
                return Err(self.problem(Some(name), "two columns have the same name"));
            }
            self.header.push(name.into());
        }
        let find = |name: &str| {
            let at = self.header.iter().position(|column| column == name);
            at.ok_or_else(|| self.problem(Some(name), "no such column"))
        };
        (self.by, self.value) = (find(&self.options.by)?, find(&self.options.value)?);
        Ok(())
    }

    fn measure(&mut self, fields: &Fields) -> Result<(), String> {
        let (expected, found) = (self.header.len(), fields.ends.len());
        if found != expected {
            let reason = format!("expected {expected} fields, found {found}");
            return Err(self.problem(None, &reason));
        }
        let (group, field) = (fields.get(self.by), fields.get(self.value));
        let value = number(field).ok_or_else(|| {
            let reason = format!("expected a number, found '{field}'");
            self.problem(Some(&self.options.value), &reason)
        })?;
        match self.groups.get_mut(group) {
            Some(values) => values.push(value),
            None => {
                self.groups.insert(group.into(), vec![value]);
            }
        }
        Ok(())
    }
}

/// A finite decimal. Rust also accepts `inf`, `nan`, `.5` and `5.`.
fn number(field: &str) -> Option<f64> {
    let digits = field.strip_prefix(['+', '-']).unwrap_or(field);
    let (mantissa, exponent) = match digits.find(['e', 'E']) {
        Some(at) => (&digits[..at], Some(&digits[at + 1..])),
        None => (digits, None),
    };
    let (whole, fraction) = match mantissa.split_once('.') {
        Some((whole, fraction)) => (whole, Some(fraction)),
        None => (mantissa, None),
    };
    let exponent = exponent.map(|text| text.strip_prefix(['+', '-']).unwrap_or(text));
    let digits = |part: &str| part.bytes().all(|byte| byte.is_ascii_digit());
    let fraction = fraction.unwrap_or("");
    let mantissa = digits(whole) && digits(fraction) && whole.len() + fraction.len() > 0;
    if !mantissa || !exponent.is_none_or(|part| !part.is_empty() && digits(part)) {
        return None;
    }
    field.parse::<f64>().ok().filter(|value| value.is_finite())
}

fn sorted(groups: Groups) -> BTreeMap<String, Vec<f64>> {
    let mut groups: BTreeMap<_, _> = groups.into_iter().collect();
    for values in groups.values_mut() {
        values.sort_unstable_by(f64::total_cmp);
    }
    groups
}

fn summary(groups: Groups) -> Result<String, String> {
    let mut output = String::from("group,count,mean,median,stddev,min,max\n");
    for (group, values) in sorted(groups) {
        let count = values.len() as f64;
        let mean = values.iter().sum::<f64>() / count;
        let squares: f64 = values.iter().map(|x| (x - mean) * (x - mean)).sum();
        let deviation = (squares / count).sqrt();
        if !mean.is_finite() || !deviation.is_finite() {
            return Err("a statistic is out of range".into());
        }
        let (min, max) = (values[0], values[values.len() - 1]);
        let (group, count) = (quoted(&group), values.len());
        let median = median(&values);
        writeln!(
            output,
            "{group},{count},{mean},{median},{deviation},{min},{max}"
        )
        .unwrap();
    }
    Ok(output)
}

fn compare(before: Groups, after: Groups) -> String {
    let (before, after) = (sorted(before), sorted(after));
    let mut medians: BTreeMap<&str, [Option<f64>; 2]> = BTreeMap::new();
    for (side, groups) in [&before, &after].into_iter().enumerate() {
        for (group, values) in groups {
            medians.entry(group).or_default()[side] = Some(median(values));
        }
    }
    let mut output = String::from("group,before,after,change,status\n");
    for (group, medians) in medians {
        let group = quoted(group);
        match medians {
            [Some(before), Some(after)] => {
                let change = if before == 0.0 {
                    String::new()
                } else {
                    ((after - before) / before.abs() * 100.0).to_string()
                };
                writeln!(output, "{group},{before},{after},{change},both")
            }
            [Some(before), None] => writeln!(output, "{group},{before},,,only before"),
            [None, Some(after)] => writeln!(output, "{group},,{after},,only after"),
            [None, None] => unreachable!("a group is in one of the files"),
        }
        .unwrap();
    }
    output
}

/// The middle of sorted values, or halfway between the middle two.
fn median(values: &[f64]) -> f64 {
    let middle = values.len() / 2;
    let high = values[middle];
    if values.len() % 2 == 1 {
        return high;
    }
    let low = values[middle - 1];
    // Neither form overflows where the other one is used.
    if high / 2.0 - low / 2.0 > 8e307 {
        low * 0.5 + high * 0.5
    } else {
        high - (high - low) * 0.5
    }
}

fn quoted(field: &str) -> String {
    if field.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", field.replace('"', "\"\""))
    } else {
        field.into()
    }
}
