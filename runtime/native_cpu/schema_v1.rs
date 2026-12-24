//! Private word ABI of the codecs of `std.schema`. The interpreter compiles the
//! same checks, limits and messages.
use super::{
    bytes_v1::take_text,
    flat::known_layout,
    flat_wire::{Kind, Value},
    rows_v1::{Block, Rows, publish, schema},
    tokens_v1::{self as json, text},
    wire,
};
use crate::shared::Arc;
use std::borrow::Cow;

#[path = "../../src/composite/scalars/schema/codec.rs"]
#[allow(dead_code)] // The compiler compares layouts.
mod codec;
use codec::{Layout, Shape, Sink, Source};

/// What `nc_schema_read_v1` reads, as `native_ssa/codecs.rs` numbers it.
const INGEST: u64 = 0;
const PARSE: u64 = 1;

impl<'a> Layout for Value<'a> {
    type Name = Cow<'a, str>;

    fn shape(&self) -> Shape<'_, Self> {
        match self {
            Self::Unit => Shape::Unit,
            Self::Tuple(items) => Shape::Tuple(items),
            Self::Record(fields) => Shape::Record(fields),
            Self::Leaf(Kind::Scalar(wire::Kind::I64)) => Shape::Int,
            Self::Leaf(Kind::Scalar(wire::Kind::F64)) => Shape::Real,
            Self::Leaf(Kind::Scalar(wire::Kind::Bool)) => Shape::Bool,
            Self::Leaf(Kind::Scalar(wire::Kind::String)) => Shape::String,
            _ => unreachable!("checked schema field type"),
        }
    }
}

/// The lanes of a record that is read. The words of a text borrow from `texts`.
struct Lanes {
    words: Vec<u64>,
    texts: Vec<Arc<str>>,
}

impl<L: Layout> Sink<L> for Lanes {
    fn int(&mut self, n: i64) {
        self.words.push(n as u64);
    }

    fn real(&mut self, n: f64) {
        self.words.push(n.to_bits());
    }

    fn bool(&mut self, b: bool) {
        self.words.push(b.into());
    }

    fn string(&mut self, text: &Arc<str>) {
        self.words.extend(loan(text));
        self.texts.push(text.clone());
    }

    fn unit(&mut self) {}
    fn tuple(&mut self, _: &[L]) {}
    fn record(&mut self, _: &[(L::Name, L)]) {}
}

fn loan(text: &str) -> [u64; 2] {
    match text.len() {
        0 => [0, 0],
        len => [text.as_ptr() as u64, len as u64],
    }
}

/// The lanes of a record in a row, in order.
struct Row<I>(I);

impl<I: Iterator<Item = (u64, [u64; 2])>> Row<I> {
    fn next(&mut self) -> [u64; 2] {
        self.0.next().expect("a lane for each field").1
    }
}

impl<'a, L: Layout, I: Iterator<Item = (u64, [u64; 2])>> Source<'a, L> for Row<I> {
    fn int(&mut self, _: &'a L) -> i64 {
        self.next()[0] as i64
    }

    fn real(&mut self, _: &'a L) -> f64 {
        f64::from_bits(self.next()[0])
    }

    fn bool(&mut self, _: &'a L) -> bool {
        self.next()[0] != 0
    }

    fn string(&mut self, _: &'a L) -> &'a str {
        // The caller's row outlives the call that prints it.
        unsafe { text(self.next()) }
    }
}

/// `(text, layout, version, mode, descriptor, entry)` to a block and whether
/// the allocator refused. Its only row is a Result: the tag, the lanes of the
/// record or of the version, and the error.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_schema_read_v1(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
    let [
        address,
        bytes,
        layout,
        size,
        version,
        mode,
        descriptor,
        length,
        entry,
    ] = unsafe { args.cast::<[u64; 9]>().read() };
    let input = unsafe { text([address, bytes]) };
    let row = |lanes: &mut Lanes, read: ReadRow| {
        let layout = known_layout(unsafe { text([layout, size]) }).expect("a checked layout");
        (read(version as i64, layout, input, lanes), layout.words())
    };
    let mut lanes = Lanes {
        words: vec![0],
        texts: Vec::new(),
    };
    let (outcome, width) = match mode {
        INGEST => row(&mut lanes, codec::ingest),
        PARSE => row(&mut lanes, codec::parse),
        _ => {
            let version = codec::wire_version(input);
            (version.map(|n| lanes.words.push(n as u64)), 1)
        }
    };
    if outcome.is_err() {
        lanes.words.clear();
        lanes.words.push(1);
        lanes.words.resize(1 + width, 0);
    }
    let error = outcome.err().unwrap_or_default();
    lanes.words.extend(loan(&error));
    let block = Block::allocate(schema(descriptor, length, entry), 1);
    let block = block.and_then(|mut block| block.fill(0, &lanes.words).then_some(block));
    unsafe { publish(block, out) }
}

type ReadRow = fn(i64, &'static Value<'static>, &str, &mut Lanes) -> Result<(), String>;

/// `(rows, layout, version)` to the lanes of a Result: the text, the error and
/// the tag. The only row holds the record. The document grows as it is written,
/// so a refused allocation aborts, as in the interpreter.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_schema_print_v1(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
    let [address, count, layout, size, version] = unsafe { args.cast::<[u64; 5]>().read() };
    let rows = unsafe { Rows::read(address, count) };
    let layout = known_layout(unsafe { text([layout, size]) }).expect("a checked layout");
    let printed = codec::print(version as i64, layout, &mut Row(rows.lanes(0)));
    let failed = printed.is_err();
    let text = printed.unwrap_or_else(|error| error);
    let [address, count] = take_text(text.into_bytes());
    let result = match failed {
        false => [address, count, 0, 0, 0],
        true => [0, 0, address, count, 1],
    };
    unsafe { out.cast::<[u64; 5]>().write(result) };
    0
}
