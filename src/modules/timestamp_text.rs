//! The text of a timestamp. The interpreter, programs built with Rust and the
//! native runtime compile this file.

const SECOND: i64 = 1_000_000_000;

/// Why a timestamp has no text. A refusal is an index in this list.
pub const REFUSALS: [&str; 3] = [
    "unsupported date rules; expected fixed-offset-v1",
    "invalid fixed UTC offset",
    "expected UTC or a fixed zone ±HH:MM",
];

pub fn format(nanoseconds: i64, zone: &str, rules: &str) -> Result<String, usize> {
    if rules != "fixed-offset-v1" {
        return Err(0);
    }
    let (offset, suffix) = match zone.as_bytes() {
        b"UTC" => (0, "Z"),
        [sign @ (b'+' | b'-'), h1, h2, b':', m1, m2]
            if [h1, h2, m1, m2].into_iter().all(u8::is_ascii_digit) =>
        {
            let hour = (h1 - b'0') * 10 + (h2 - b'0');
            let minute = (m1 - b'0') * 10 + (m2 - b'0');
            if hour > 23 || minute > 59 || zone == "-00:00" {
                return Err(1);
            }
            let offset = i64::from(hour) * 3600 + i64::from(minute) * 60;
            (if *sign == b'-' { -offset } else { offset }, zone)
        }
        _ => return Err(2),
    };
    let seconds = nanoseconds.div_euclid(SECOND) + offset;
    let nanos = nanoseconds.rem_euclid(SECOND);
    let (year, month, day) = civil_date(seconds.div_euclid(86_400));
    let day_seconds = seconds.rem_euclid(86_400);
    let (hour, minute, second) = (day_seconds / 3600, day_seconds / 60 % 60, day_seconds % 60);
    Ok(format!(
        "{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{nanos:09}{suffix}"
    ))
}

fn civil_date(mut days: i64) -> (i64, usize, i64) {
    fn leap(year: i64) -> bool {
        year % 4 == 0 && (year % 100 != 0 || year % 400 == 0)
    }
    fn year_days(year: i64) -> i64 {
        365 + i64::from(leap(year))
    }
    // Signed nanoseconds restrict the search to fewer than 300 years on
    // either side of the epoch, including after applying a zone offset.
    let mut year = 1970;
    while days < 0 {
        year -= 1;
        days += year_days(year);
    }
    while days >= year_days(year) {
        days -= year_days(year);
        year += 1;
    }
    let months = [
        31,
        28 + i64::from(leap(year)),
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    for (index, len) in months.into_iter().enumerate() {
        if days < len {
            return (year, index + 1, days + 1);
        }
        days -= len;
    }
    unreachable!("day is within the selected year")
}
