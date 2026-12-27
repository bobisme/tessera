//! Private word ABI of `serializeSorted` for every table that
//! `nc_rows_sorted_v1` does not write: composite keys and nested values. The
//! text is that of `sorted_json` in the interpreter.
use super::{
    bytes_v1::own_text,
    flat::{known_layout, serde_text},
    flat_wire::{Container, Kind, RowField, Value as Layout},
    rows_v1::{Json, Rows, order_of_keys},
    wire,
};
use std::{
    fmt::{Error, Result, Write},
    slice, str,
};

/// The lanes of one row that are not written yet.
struct Lanes<'a> {
    rows: Rows<'a>,
    row: usize,
    next: usize,
}

impl<'a> Lanes<'a> {
    fn of(rows: Rows<'a>, row: usize) -> Self {
        Self { rows, row, next: 0 }
    }

    fn take(&mut self) -> [u64; 2] {
        let words = self.rows.lane_words(self.row, self.next);
        self.next += 1;
        words.expect("a lane of the layout")
    }

    fn tag(&mut self) -> usize {
        self.take()[0] as usize
    }

    /// Pass over a value that is not there.
    fn skip(&mut self, layout: &Layout<'_>) {
        layout.lanes(&mut |_| self.next += 1);
    }
}

unsafe fn bytes<'a>([address, count]: [u64; 2]) -> &'a [u8] {
    match count {
        0 => &[],
        count => unsafe { slice::from_raw_parts(address as *const u8, count as usize) },
    }
}

fn text<'a>(words: [u64; 2]) -> &'a str {
    unsafe { str::from_utf8_unchecked(bytes(words)) }
}

// Closures are passed by reference, so that the code below exists once.
fn list(
    out: &mut Json,
    count: usize,
    item: &mut dyn FnMut(usize, &mut Json) -> Result,
) -> Result {
    out.write_str("[")?;
    for at in 0..count {
        if at > 0 {
            out.write_str(",")?;
        }
        item(at, out)?;
    }
    out.write_str("]")
}

/// `{"name": VALUE}`.
fn tagged(name: &str, layout: &Layout<'_>, lanes: &mut Lanes<'_>, out: &mut Json) -> Result {
    out.write_str("{")?;
    out.string(name)?;
    out.write_str(":")?;
    value(layout, lanes, out)?;
    out.write_str("}")
}

fn value(layout: &Layout<'_>, lanes: &mut Lanes<'_>, out: &mut Json) -> Result {
    match layout {
        Layout::Unit => out.write_str("null"),
        Layout::Typed(_, layout) => value(layout, lanes, out),
        Layout::Leaf(_) | Layout::Collection(..) => leaf(layout, lanes.take(), out).map(drop),
        Layout::Tuple(items) => list(out, items.len(), &mut |at, out| {
            value(&items[at], lanes, out)
        }),
        // The fields lie in the order of the type, and are written by name.
        Layout::Record(fields) => {
            let mut sorted: Vec<(&str, _, _)> = Vec::new();
            sorted.try_reserve_exact(fields.len()).map_err(|_| Error)?;
            for (name, field) in fields {
                let place = sorted.partition_point(|&(other, ..)| other < &**name);
                sorted.insert(place, (&**name, field, lanes.next));
                lanes.skip(field);
            }
            let end = lanes.next;
            out.write_str("{")?;
            for (at, (name, field, start)) in sorted.into_iter().enumerate() {
                if at > 0 {
                    out.write_str(",")?;
                }
                out.string(name)?;
                out.write_str(":")?;
                lanes.next = start;
                value(field, lanes, out)?;
            }
            lanes.next = end;
            out.write_str("}")
        }
        Layout::Option(item) => match lanes.tag() {
            0 => {
                lanes.skip(item);
                out.write_str("null")
            }
            _ => tagged("some", item, lanes, out),
        },
        Layout::Result(cases) => match lanes.tag() {
            0 => {
                tagged("ok", &cases[0], lanes, out)?;
                lanes.skip(&cases[1]);
                Ok(())
            }
            _ => {
                lanes.skip(&cases[0]);
                match &cases[1] {
                    // As in `sorted_json`, this error has no name around it.
                    error @ Layout::Leaf(Kind::Utf8Error) => value(error, lanes, out),
                    error => tagged("err", error, lanes, out),
                }
            }
        },
        Layout::Vector(_) => {
            out.write_str("{\"cells\":")?;
            let count = leaf(&Layout::Leaf(Kind::Sequence), lanes.take(), out)?;
            write!(out, ",\"shape\":[{count}]}}")
        }
        Layout::Array(extents, storage) => {
            out.write_str("{\"cells\":")?;
            let count = leaf(storage, lanes.take(), out)?;
            out.write_str(",\"shape\":")?;
            list(out, extents.len(), &mut |_, out| match extents.len() {
                1 => write!(out, "{count}"),
                _ => write!(out, "{}", lanes.tag()),
            })?;
            out.write_str("}")
        }
        Layout::Range(..)
        | Layout::Named(_)
        | Layout::Variant(_)
        | Layout::Boxed(_)
        | Layout::Recursive(_) => {
            unreachable!("the compiler refuses this layout")
        }
    }
}

/// The value of one lane, and how many items it has.
fn leaf(layout: &Layout<'_>, words: [u64; 2], out: &mut Json) -> std::result::Result<usize, Error> {
    let word = words[0];
    let int = word as i64;
    match layout {
        Layout::Collection(container, item) => {
            let item = |lanes: &mut Lanes<'_>, out: &mut Json| value(item, lanes, out);
            return rows(*container, words, &item, out);
        }
        &Layout::Leaf(Kind::Rows(container, key, item)) => {
            let write = |field, lanes: &mut Lanes<'_>, out: &mut Json| match (field, lanes.take()) {
                (RowField::Int, [word, _]) => out.write_str(&super::large_v1::show(word as i64)),
                (RowField::Rune, [word, _]) => rune(word, out),
                (RowField::String, words) => out.string(text(words)),
            };
            let row = |lanes: &mut Lanes<'_>, out: &mut Json| match item {
                None => write(key, lanes, out),
                Some(item) => list(out, 2, &mut |at, out| {
                    write(if at == 0 { key } else { item }, lanes, out)
                }),
            };
            return rows(container, words, &row, out);
        }
        Layout::Leaf(kind) => match kind {
            Kind::Scalar(wire::Kind::I64) => out.write_str(&super::large_v1::show(int)),
            Kind::Timestamp | Kind::Duration => {
                write!(out, "{int}")
            }
            Kind::Scalar(wire::Kind::F64 | wire::Kind::F32) | Kind::Key => {
                out.write_str(&serde_text(*kind, words).ok_or(Error)?)
            }
            Kind::Scalar(wire::Kind::Bool) => write!(out, "{}", word != 0),
            Kind::Scalar(wire::Kind::String) => out.string(text(words)),
            Kind::Rune => rune(word, out),
            Kind::Bytes => {
                let bytes = unsafe { bytes(words) };
                list(out, bytes.len(), &mut |at, out| write!(out, "{}", bytes[at]))
            }
            Kind::Utf8Error => write!(out, "{{\"byteOffset\":{word}}}"),
            Kind::Sequence | Kind::Pairs | Kind::Mask => {
                let items: &[i64] = match words {
                    [_, 0] => &[],
                    [address, count] => unsafe {
                        slice::from_raw_parts(address as *const i64, count as usize)
                    },
                };
                let count = items.len() / if kind.pairs() { 2 } else { 1 };
                list(out, count, &mut |at, out| match kind {
                    Kind::Pairs => write!(out, "[{},{}]", items[at * 2], items[at * 2 + 1]),
                    Kind::Mask => write!(out, "{}", items[at] != 0),
                    _ => out.write_str(&super::large_v1::show(items[at])),
                })?;
                return Ok(count);
            }
            Kind::Rows(..) => unreachable!("written above"),
            Kind::OptionalInt
            | Kind::Nested(_)
            | Kind::Boxed
            | Kind::IoError
            | Kind::Instant => {
                unreachable!("the compiler refuses this layout")
            }
        },
        // Without the layout: its `Debug` would add 10 KB to these programs.
        _ => unreachable!("the layout is no lane"),
    }?;
    Ok(1)
}

fn rune(word: u64, out: &mut Json) -> Result {
    let rune = char::from_u32(word as u32).ok_or(Error)?;
    out.string(rune.encode_utf8(&mut [0; 4]))
}

/// A sequence in its order, or a table in that of its keys.
fn rows(
    container: Container,
    [address, count]: [u64; 2],
    item: &dyn Fn(&mut Lanes<'_>, &mut Json) -> Result,
    out: &mut Json,
) -> std::result::Result<usize, Error> {
    let rows = unsafe { Rows::read(address, count) };
    let order = match container {
        Container::Sequence => None,
        _ => Some(order_of_keys(rows).ok_or(Error)?),
    };
    list(out, rows.len(), &mut |at, out| {
        let row = order.as_ref().map_or(at, |order| order[at] as usize);
        item(&mut Lanes::of(rows, row), out)
    })?;
    Ok(rows.len())
}

/// `(table, layout)`: `(address, bytes, refused)` of its JSON, by key order.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_rows_json_v1(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
    let [address, count, layout, length] = unsafe { args.cast::<[u64; 4]>().read() };
    let layout = known_layout(text([layout, length])).expect("a layout that the compiler checked");
    let mut json = Json::default();
    let written = leaf(layout, [address, count], &mut json).is_ok();
    let owned = written.then(|| own_text(json.0.into())).flatten();
    let [address, count] = owned.unwrap_or_default();
    unsafe {
        out.cast::<[u64; 3]>()
            .write([address, count, owned.is_none().into()])
    };
    0
}
