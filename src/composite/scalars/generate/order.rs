//! Numbers that grow from line to line, as the times and days of a log do: a
//! line that was moved, repeated or added gets one that fits its new place.
use super::Source;
use std::{collections::BTreeMap, ops::Range};

/// Fewest steps upwards that show an order, and how many there must be for each
/// step down: a careful author also gives an example of what is refused.
const STEPS: usize = 3;
/// Most places that are looked at, so that a long text costs little.
const PLACES: usize = 100;

/// A word made of one number, a date with the year first, a time of day, or
/// both: as one number that grows with it.
#[derive(Clone, Copy)]
struct Form {
    date: bool,
    /// The numbers of the time: none, `HH:MM` or `HH:MM:SS`.
    clock: usize,
}

impl Form {
    /// What a day adds to the value.
    fn day(self) -> i64 {
        match self.clock {
            0 => 1,
            2 => 24 * 60,
            _ => 24 * 60 * 60,
        }
    }
}

/// Where a number stands: the first word of the line if it has no digit, the
/// position of the word, and the word without its digits.
type Place = (String, usize, String);

struct Number {
    place: Place,
    at: Range<usize>,
    form: Form,
    value: i64,
}

fn digits(word: &str) -> Vec<Range<usize>> {
    super::lines::runs(word, |c| c.is_ascii_digit())
}

fn read(word: &str) -> Option<(Form, i64)> {
    let runs = digits(word);
    let numbers: Option<Vec<i64>> = runs
        .iter()
        .map(|at| word[at.clone()].parse().ok())
        .collect();
    let numbers = numbers?;
    if let [number] = numbers[..] {
        let form = Form {
            date: false,
            clock: 0,
        };
        return (number < i64::MAX / 4).then_some((form, number));
    }
    let gap = |i: usize| &word[runs[i].end..runs[i + 1].start];
    let date = numbers.len() >= 3
        && runs[0].len() == 4
        && gap(0) == gap(1)
        && matches!(gap(0), "-" | "/" | ".");
    let from = if date { 3 } else { 0 };
    let clock = numbers.len() - from;
    let mut timed = from + 1..numbers.len();
    if !matches!((date, clock), (true, 0) | (_, 2 | 3))
        || !timed.all(|i| gap(i - 1) == ":" && runs[i].len() == 2 && numbers[i] < 60)
    {
        return None;
    }
    let mut value = 0;
    let form = Form { date, clock };
    for number in &numbers[from..] {
        value = number.checked_add(value * 60)?;
    }
    if date {
        let (year, month, day) = (numbers[0], numbers[1], numbers[2]);
        let days = days(year, month, day)?;
        value += days * form.day();
    }
    (value < i64::MAX / 4).then_some((form, value))
}

/// Days since 1970-01-01, if there is such a date.
fn days(year: i64, month: i64, day: i64) -> Option<i64> {
    // Years that start in March have the leap day at their end.
    let y = if month < 3 { year - 1 } else { year };
    let of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let days = y * 365 + y.div_euclid(4) - y.div_euclid(100) + y.div_euclid(400);
    let days = days + of_year - 719_468;
    (civil_date(days) == (year, month, day)).then_some(days)
}

fn civil_date(days: i64) -> (i64, i64, i64) {
    let days = days + 719_468;
    let era = days.div_euclid(146_097);
    let of_era = days.rem_euclid(146_097);
    let y = (of_era - of_era / 1460 + of_era / 36_524 - of_era / 146_096) / 365;
    let of_year = of_era - (365 * y + y / 4 - y / 100);
    let m = (5 * of_year + 2) / 153;
    let month = if m < 10 { m + 3 } else { m - 9 };
    let day = of_year - (153 * m + 2) / 5 + 1;
    (y + era * 400 + i64::from(month < 3), month, day)
}

/// The word with another value.
fn written(word: &str, form: Form, value: i64) -> String {
    let mut numbers = vec![];
    let mut rest = value;
    if form.date {
        let day = form.day();
        let (year, month, date) = civil_date(value.div_euclid(day));
        numbers.extend([year, month, date]);
        rest = value.rem_euclid(day);
    }
    match form.clock {
        2 => numbers.extend([rest / 60, rest % 60]),
        3 => numbers.extend([rest / 3600, rest / 60 % 60, rest % 60]),
        _ if !form.date => numbers.push(value),
        _ => {}
    }
    let mut text = String::new();
    let mut end = 0;
    for (at, number) in digits(word).into_iter().zip(numbers) {
        let old = &word[at.clone()];
        let padded = old.starts_with('0') || form.date || form.clock > 0;
        let width = if padded { old.len() } else { 0 };
        text += &word[end..at.start];
        text += &format!("{number:0width$}");
        end = at.end;
    }
    text + &word[end..]
}

fn numbers(line: &str) -> Vec<Number> {
    let words = super::lines::runs(line, |c| {
        !c.is_whitespace() && !matches!(c, ',' | ';' | '|')
    });
    let first = words.first().map_or("", |at| &line[at.clone()]);
    let kind = if first.contains(|c: char| c.is_ascii_digit()) {
        ""
    } else {
        first
    };
    let numbers = words.iter().enumerate().filter_map(|(i, at)| {
        let word = &line[at.clone()];
        let (form, value) = read(word)?;
        let shape = word.replace(|c: char| c.is_ascii_digit(), "");
        Some(Number {
            place: (kind.to_owned(), i, shape),
            at: at.clone(),
            form,
            value,
        })
    });
    numbers.collect()
}

/// Places whose numbers grow together, such as the times of all kinds of lines.
pub(super) struct Order {
    places: Vec<Place>,
    /// Steps from one number to the next in the examples.
    gaps: Vec<i64>,
    /// No two numbers were equal.
    strict: bool,
    /// The largest value, if a time of day stays below 24 hours.
    last: i64,
}

/// Numbers by text and line.
type Values = BTreeMap<(usize, usize), i64>;

/// The steps between neighbours in the same text.
fn steps(values: &Values) -> Vec<i64> {
    let pairs = values.iter().zip(values.iter().skip(1));
    let pairs = pairs.filter(|((a, _), (b, _))| a.0 == b.0);
    pairs.map(|((_, a), (_, b))| b - a).collect()
}

/// How many steps go down, if they are few enough.
fn downs(steps: &[i64]) -> Option<usize> {
    let up = steps.iter().filter(|&&step| step > 0).count();
    let down = steps.iter().filter(|&&step| step < 0).count();
    (down * STEPS <= up).then_some(down)
}

pub(super) fn learn(texts: &[Vec<String>]) -> Vec<Order> {
    let mut found: BTreeMap<(usize, String, String), (Form, Values)> = BTreeMap::new();
    for (t, lines) in texts.iter().enumerate() {
        for (l, line) in lines.iter().enumerate() {
            for number in numbers(line) {
                let (kind, i, shape) = number.place;
                if found.len() < PLACES || found.contains_key(&(i, shape.clone(), kind.clone())) {
                    let entry = found.entry((i, shape, kind));
                    let (_, values) = entry.or_insert((number.form, Values::new()));
                    values.insert((t, l), number.value);
                }
            }
        }
    }
    let mut chains: Vec<(Vec<Place>, Form, Values)> = vec![];
    for ((i, shape, kind), (form, values)) in found {
        let Some(own) = downs(&steps(&values)) else {
            continue;
        };
        // Kinds of lines share a clock if their numbers grow together. The
        // same position is the likeliest. A line has one number of a clock.
        let mut order: Vec<usize> = (0..chains.len()).collect();
        order.sort_by_key(|&at| chains[at].0.iter().all(|place| place.1 != i));
        let joined = order.into_iter().find_map(|at| {
            let (places, _, others) = &chains[at];
            if places
                .iter()
                .any(|place| place.0 == kind || place.2 != shape)
            {
                return None;
            }
            let before = own + downs(&steps(others))?;
            let mut all = others.clone();
            all.extend(&values);
            (downs(&steps(&all))? <= before + 1).then_some((at, all))
        });
        let place = (kind, i, shape);
        if let Some((at, all)) = joined {
            chains[at].0.push(place);
            chains[at].2 = all;
        } else {
            chains.push((vec![place], form, values));
        }
    }
    let orders = chains.into_iter().filter_map(|(places, form, values)| {
        let steps = steps(&values);
        let gaps: Vec<_> = steps.iter().copied().filter(|&step| step > 0).collect();
        let most = values.values().copied().max()?;
        let of_day = !form.date && form.clock > 0 && most < form.day();
        (gaps.len() >= STEPS).then(|| Order {
            places,
            gaps,
            strict: !steps.contains(&0),
            last: if of_day { form.day() - 1 } else { i64::MAX / 2 },
        })
    });
    orders.collect()
}

/// Make the numbers grow again after the lines were changed. A quarter of the
/// texts stay as they are: a tool must refuse those, or needs no order.
pub(super) fn repair(orders: &[Order], source: &mut Source, lines: &mut [String]) {
    if orders.is_empty() || source.below(4) == 0 {
        return;
    }
    for order in orders {
        let mut places = vec![];
        let mut values = vec![];
        for (i, line) in lines.iter().enumerate() {
            let mut numbers = numbers(line).into_iter();
            if let Some(number) = numbers.find(|number| order.places.contains(&number.place)) {
                values.push(number.value);
                places.push((i, number.at, number.form));
            }
        }
        let before = values.clone();
        // Examples without equal numbers do not show that those are refused.
        let least = i64::from(order.strict && source.below(4) > 0);
        order.grow(source, &mut values, least);
        for (((i, at, form), old), new) in places.into_iter().zip(before).zip(values) {
            if new != old {
                let word = written(&lines[i][at.clone()], form, new);
                lines[i].replace_range(at, &word);
            }
        }
    }
}

impl Order {
    fn grow(&self, source: &mut Source, values: &mut [i64], least: i64) {
        for i in 1..values.len() {
            let from = values[i - 1] + least;
            if values[i] >= from {
                continue;
            }
            let gap = source.pick(&self.gaps);
            let low = match i.checked_sub(2) {
                Some(at) => values[at] + least,
                None => (values[i] - gap).max(0),
            };
            let high = values[i] - least;
            // This number, the one before or the rest can be out of place.
            match source.below(3) {
                0 if values.get(i + 1).is_some_and(|next| next - least >= from) => {
                    values[i] = inside(source, from, values[i + 1] - least);
                }
                1 if low <= high => values[i - 1] = inside(source, low, high),
                _ => {
                    let by = values[i - 1] + gap - values[i];
                    let most = values[i..].iter().copied().max().unwrap_or(0);
                    if most + by <= self.last {
                        values[i..].iter_mut().for_each(|value| *value += by);
                    } else {
                        let end = self.last.min(values[i - 1] + gap).max(from);
                        values[i] = inside(source, from, end);
                    }
                }
            }
        }
    }
}

/// A number in `low..=high`, often one of the ends.
fn inside(source: &mut Source, low: i64, high: i64) -> i64 {
    match source.below(4) {
        0 => low,
        1 => high,
        _ => source.between(low, high + 1),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::random::Key;

    fn texts(texts: &[&str]) -> Vec<Vec<String>> {
        let lines = |text: &&str| text.lines().map(str::to_owned).collect();
        texts.iter().map(lines).collect()
    }

    /// The text after each of many repairs.
    fn repaired(orders: &[Order], text: &str) -> Vec<String> {
        let one = |seed| {
            let mut source = Source {
                key: Key::new(seed),
                next: 0,
                size: 8,
                words: vec![],
                input: 0,
            };
            let mut lines = texts(&[text]).remove(0);
            repair(orders, &mut source, &mut lines);
            lines.join("\n")
        };
        (0..200).map(one).collect()
    }

    fn values(text: &str, word: usize) -> Vec<i64> {
        let words = text.lines().map(|line| line.split(' ').nth(word).unwrap());
        words.map(|word| read(word).unwrap().1).collect()
    }

    #[test]
    fn words_are_read_and_written_as_one_number() {
        for (word, more, next) in [
            ("7", 3, "10"),
            ("#009", 1, "#010"),
            ("08:59", 1, "09:00"),
            ("[9:59]", 1, "[10:00]"),
            ("08:59:59", 1, "09:00:00"),
            ("2024-02-28", 2, "2024-03-01"),
            ("2024-12-31T23:59", 1, "2025-01-01T00:00"),
        ] {
            let (form, value) = read(word).unwrap();
            assert_eq!(written(word, form, value), word);
            assert_eq!(written(word, form, value + more), next);
        }
        for word in ["ann", "1-2", "2024-02-31", "08:75", "1:2:3:4"] {
            assert!(read(word).is_none(), "{word}");
        }
    }

    #[test]
    fn a_line_out_of_place_gets_a_fitting_time() {
        let given = [
            "08:05 in a\n08:20 in b\n10:00 out a\n10:30 out b",
            "07:00 in c",
        ];
        let orders = learn(&texts(&given));
        let all = repaired(&orders, "08:05 in a\n10:00 out a\n08:05 in a\n10:30 out b");
        let grows = |text: &&String| values(text, 0).is_sorted_by(|a, b| a <= b);
        let sorted = all.iter().filter(grows).count();
        assert!((130..170).contains(&sorted), "{sorted} of 200");
        assert!(all.iter().all(|text| !text.contains("24:")));
        // A text in order stays as it is.
        assert!(
            repaired(&orders, given[0])
                .iter()
                .all(|text| text == given[0])
        );
    }

    #[test]
    fn kinds_of_lines_share_a_clock_at_different_places() {
        let given = [
            "tank a 90\nopen a at 5\ntank b 70\ndraw a 60 at 9\ndraw a 3 at 12\nopen b at 40",
            "tank c 80\nopen c at 7\ndraw c 9 at 30",
        ];
        let orders = learn(&texts(&given));
        assert_eq!(orders.len(), 1);
        assert_eq!(orders[0].places.len(), 2);
        assert!(orders[0].strict);
    }

    #[test]
    fn numbers_without_order_are_left_alone() {
        let given = ["seat a 3\nseat b 2\nseat c 5\nseat d 1\nseat e 4"];
        assert!(learn(&texts(&given)).is_empty());
        // One example of a refused step back does not hide the order.
        let given = ["1 a\n4 b\n5 c", "3 a\n8 b", "6 a\n2 b"];
        assert_eq!(learn(&texts(&given)).len(), 1);
    }
}
