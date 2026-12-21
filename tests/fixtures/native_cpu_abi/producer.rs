//! Standalone Rust producer. The C consumer builds against its own header.
mod wire;

use std::{
    collections::HashMap,
    ffi::c_void,
    fmt,
    io::Write,
    mem::{align_of, size_of, size_of_val},
    ops::Range,
    panic::catch_unwind,
    ptr, slice, str,
    sync::{
        LazyLock, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};
use wire::*;

const ELEMENT_LIMIT: u64 = 16_777_216;

fn region(address: usize, bytes: u64, align: usize) -> Result<Range<usize>, u32> {
    if bytes == 0 {
        return Ok(0..0);
    }
    if bytes > isize::MAX as u64 {
        return Err(BAD_SIZE);
    }
    if address == 0 || !address.is_multiple_of(align) {
        return Err(BAD_POINTER);
    }
    let end = address.checked_add(bytes as usize).ok_or(BAD_SIZE)?;
    Ok(address..end)
}

unsafe fn read_record<T: Copy>(value: *const T) -> Result<(T, Range<usize>), u32> {
    let range = region(value.addr(), size_of::<T>() as u64, align_of::<T>())?;
    // The native caller guarantees initialized, stable metadata in this range.
    Ok((unsafe { value.read() }, range))
}

unsafe fn request(raw: *const c_void, accessible: u64) -> Result<(Request, Range<usize>), u32> {
    if accessible < size_of::<Request>() as u64 {
        return Err(BAD_SIZE);
    }
    let range = region(raw.addr(), accessible, align_of::<Request>())?;
    let (request, _) = unsafe { read_record(raw.cast::<Request>()) }?;
    if !(size_of::<Request>() as u64..=accessible).contains(&u64::from(request.size)) {
        return Err(BAD_SIZE);
    }
    if request.major != 1 || request.minimum_minor != 0 {
        return Err(BAD_VERSION);
    }
    if request.byte_order != 1 || request.pointer_bits != 64 || request.size_bits != 64 {
        return Err(BAD_TARGET);
    }
    if request.reserved != [0; 5]
        || request.required_features & !SUPPORTED != 0
        || request.required_features & BASE == 0
    {
        return Err(BAD_FEATURES);
    }
    Ok((request, range))
}

fn array_range(array: &Array) -> Result<(Range<usize>, usize), u32> {
    let rank = array.rank as usize;
    if array.kind != I64
        || rank > RANK_MAX
        || !array.bytes.is_multiple_of(size_of::<i64>() as u64)
        || array.shape[rank..].iter().any(|&n| n != 0)
        || array.strides[rank..].iter().any(|&s| s != 0)
    {
        return Err(BAD_LAYOUT);
    }
    let nonzero_product = array.shape[..rank].iter().try_fold(1u64, |n, &axis| {
        n.checked_mul(axis.max(1))
            .filter(|&count| count <= ELEMENT_LIMIT)
            .ok_or(BAD_LAYOUT)
    })?;
    let mut count = 1u64;
    for i in (0..rank).rev() {
        if array.strides[i] != count {
            return Err(BAD_LAYOUT);
        }
        count *= array.shape[i];
    }
    debug_assert!(count <= nonzero_product);
    let end = array.offset.checked_add(count).ok_or(BAD_LAYOUT)?;
    if end > array.bytes / size_of::<i64>() as u64 {
        return Err(BAD_LAYOUT);
    }
    let range = region(array.data.addr(), array.bytes, align_of::<i64>())?;
    Ok((range, count as usize))
}

fn validate_scalar(value: Scalar) -> Result<(), u32> {
    let valid = match value.kind {
        I64 => true,
        F32 => value.bits <= u64::from(u32::MAX) && f32::from_bits(value.bits as u32).is_finite(),
        F64 => f64::from_bits(value.bits).is_finite(),
        BOOL => value.bits <= 1,
        _ => false,
    };
    if valid && value.reserved == 0 {
        Ok(())
    } else {
        Err(BAD_VALUE)
    }
}

fn text_range(value: Text) -> Result<Range<usize>, u32> {
    if value.reserved != 0 || !matches!(value.kind, UTF8 | BYTES) {
        return Err(BAD_VALUE);
    }
    region(value.data.addr(), value.len, 1)
}

fn overlaps(left: &Range<usize>, right: &Range<usize>) -> bool {
    !left.is_empty() && !right.is_empty() && left.start < right.end && right.start < left.end
}

enum Blob {
    Array(Vec<i64>),
    Diagnostic(Vec<u8>),
}

impl Blob {
    fn bytes(&self) -> &[u8] {
        match self {
            Self::Array(cells) => {
                // Integers have no padding; the allocation stays borrowed under the registry lock.
                unsafe {
                    slice::from_raw_parts(
                        cells.as_ptr().cast::<u8>(),
                        size_of_val(cells.as_slice()),
                    )
                }
            }
            Self::Diagnostic(bytes) => bytes,
        }
    }

    fn alignment(&self) -> usize {
        match self {
            Self::Array(_) => align_of::<i64>(),
            Self::Diagnostic(_) => 1,
        }
    }
}

#[derive(Default)]
struct Owned {
    last: u64,
    blobs: HashMap<u64, Blob>,
}

static OWNERS: LazyLock<Mutex<Owned>> = LazyLock::new(Mutex::default);
static ACTIVE_STAGES: AtomicU64 = AtomicU64::new(0);
static PREFIX_AT_FAILURE: AtomicU64 = AtomicU64::new(0);
static REFUSE_NEXT_STAGE: AtomicBool = AtomicBool::new(false);

fn publish(blob: Blob) -> Result<u64, u32> {
    let mut owners = OWNERS.lock().map_err(|_| INTERNAL)?;
    let token = owners.last.checked_add(1).ok_or(INTERNAL)?;
    owners.blobs.try_reserve(1).map_err(|_| INTERNAL)?;
    owners.blobs.insert(token, blob);
    owners.last = token;
    Ok(token)
}

struct Stage(Vec<i64>);

impl Stage {
    fn new(count: usize) -> Result<Self, u32> {
        let mut cells = Vec::new();
        if REFUSE_NEXT_STAGE.swap(false, Ordering::Relaxed) {
            return Err(INTERNAL);
        }
        cells.try_reserve_exact(count).map_err(|_| INTERNAL)?;
        ACTIVE_STAGES.fetch_add(1, Ordering::Relaxed);
        Ok(Self(cells))
    }
}

impl Drop for Stage {
    fn drop(&mut self) {
        ACTIVE_STAGES.fetch_sub(1, Ordering::Relaxed);
    }
}

fn abort() -> Reply {
    Reply {
        code: ABORT,
        detail: INTERNAL,
        ..Reply::default()
    }
}

fn checked_diagnostic(record: fmt::Arguments<'_>) -> Reply {
    // The fixture only uses short fixed records and an index bounded by ELEMENT_LIMIT.
    let mut diagnostic = Vec::new();
    if diagnostic.try_reserve_exact(256).is_err() || diagnostic.write_fmt(record).is_err() {
        return abort();
    }
    let len = diagnostic.len() as u64;
    match publish(Blob::Diagnostic(diagnostic)) {
        Ok(token) => Reply {
            code: CHECKED,
            diagnostic_len: len,
            diagnostic_owner: token,
            ..Reply::default()
        },
        Err(_) => abort(),
    }
}

unsafe fn call(
    raw: *const c_void,
    accessible: u64,
    args: *const FixtureArgs,
    destination: *const Destination,
) -> Result<Reply, u32> {
    let (request, request_range) = unsafe { request(raw, accessible) }?;
    if request.required_features & FIXTURE_REQUIRED != FIXTURE_REQUIRED {
        return Err(BAD_FEATURES);
    }
    let (args, args_range) = unsafe { read_record(args) }?;
    let (destination, destination_range) = unsafe { read_record(destination) }?;
    let (array_range, count) = array_range(&args.array)?;
    let label_range = text_range(args.label)?;
    validate_scalar(args.probe)?;

    let result_len = (count * size_of::<i64>()) as u64;
    match destination.mode {
        INTO if destination.reserved == 0 => {
            let output = region(
                destination.data.addr(),
                destination.capacity,
                align_of::<i64>(),
            )?;
            if destination.capacity < result_len {
                return Err(SHORT_BUFFER);
            }
            for input in [
                request_range,
                args_range,
                destination_range,
                array_range,
                label_range,
            ] {
                if overlaps(&output, &input) {
                    return Err(OVERLAP);
                }
            }
        }
        OWNED
            if destination.reserved == 0
                && destination.data.is_null()
                && destination.capacity == 0 =>
        {
            if request.required_features & OWNED_RESULT == 0 {
                return Err(BAD_FEATURES);
            }
        }
        _ => return Err(BAD_VALUE),
    }
    if args.label.kind == UTF8 && args.label.len != 0 {
        // Validated length/metadata; the caller guarantees readable bytes.
        let label = unsafe { slice::from_raw_parts(args.label.data, args.label.len as usize) };
        str::from_utf8(label).map_err(|_| BAD_VALUE)?;
    }
    let cells = if count == 0 {
        &[]
    } else {
        // The checked layout reads only the canonical contiguous subrange;
        // the native caller guarantees its initialized, stable backing.
        unsafe {
            slice::from_raw_parts(
                args.array
                    .data
                    .cast::<i64>()
                    .add(args.array.offset as usize),
                count,
            )
        }
    };
    let Ok(mut stage) = Stage::new(count) else {
        return Ok(checked_diagnostic(format_args!(
            "{}",
            r#"{"class":"host_abort","operation":"allocation","message":"host allocator refused output staging"}"#
        )));
    };
    for (index, &cell) in cells.iter().enumerate() {
        let Some(value) = cell.checked_abs() else {
            PREFIX_AT_FAILURE.store(stage.0.len() as u64, Ordering::Relaxed);
            drop(stage);
            return Ok(checked_diagnostic(format_args!(
                concat!(
                    "{{\"class\":\"arithmetic\",\"operation\":\"abs\",",
                    "\"message\":\"line 2: abs overflow or invalid argument at logical index {}\",",
                    "\"declaration\":{{\"line\":2,\"start\":15,\"end\":18}}}}"
                ),
                index,
            )));
        };
        stage.0.push(value);
    }
    let mut reply = Reply {
        result_len,
        ..Reply::default()
    };
    if destination.mode == OWNED {
        let Ok(token) = publish(Blob::Array(std::mem::take(&mut stage.0))) else {
            return Ok(abort());
        };
        reply.result_owner = token;
    } else if count != 0 {
        // This is the only caller-visible output write, after success.
        unsafe {
            ptr::copy_nonoverlapping(stage.0.as_ptr(), destination.data.cast::<i64>(), count)
        };
    }
    Ok(reply)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_negotiate_v1(raw: *const c_void, accessible: u64) -> u32 {
    unsafe { request(raw, accessible) }.map_or_else(|error| error, |_| OK)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_fixture_abs_v1(
    raw: *const c_void,
    accessible: u64,
    args: *const FixtureArgs,
    destination: *const Destination,
) -> Reply {
    // Rust unwind is contained in the producer; process abort is out of scope.
    match catch_unwind(|| unsafe { call(raw, accessible, args, destination) }) {
        Ok(Ok(reply)) => reply,
        Ok(Err(detail)) => Reply {
            code: ABI_ERROR,
            detail,
            ..Reply::default()
        },
        Err(_) => abort(),
    }
}

fn copy_blob(owner: u64, data: *mut c_void, capacity: u64) -> Result<(), u32> {
    let owners = OWNERS.lock().map_err(|_| INTERNAL)?;
    let blob = owners.blobs.get(&owner).ok_or(BAD_HANDLE)?;
    let bytes = blob.bytes();
    region(data.addr(), capacity, blob.alignment())?;
    if capacity < bytes.len() as u64 {
        return Err(SHORT_BUFFER);
    }
    if !bytes.is_empty() {
        // The native caller supplies an exclusive writable allocation.
        unsafe { ptr::copy_nonoverlapping(bytes.as_ptr(), data.cast::<u8>(), bytes.len()) };
    }
    Ok(())
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_blob_copy_v1(owner: u64, data: *mut c_void, capacity: u64) -> u32 {
    catch_unwind(|| copy_blob(owner, data, capacity))
        .unwrap_or(Err(INTERNAL))
        .map_or_else(|error| error, |()| OK)
}

#[unsafe(no_mangle)]
pub extern "C" fn nc_blob_release_v1(owner: u64) -> u32 {
    let release = || {
        let mut owners = OWNERS.lock().map_err(|_| INTERNAL)?;
        owners.blobs.remove(&owner).ok_or(BAD_HANDLE)?;
        Ok(())
    };
    catch_unwind(release)
        .unwrap_or(Err(INTERNAL))
        .map_or_else(|error| error, |()| OK)
}

#[unsafe(no_mangle)]
pub extern "C" fn nc_fixture_active_stages() -> u64 {
    ACTIVE_STAGES.load(Ordering::Relaxed)
}

#[unsafe(no_mangle)]
pub extern "C" fn nc_fixture_initialized_before_failure() -> u64 {
    PREFIX_AT_FAILURE.load(Ordering::Relaxed)
}

#[unsafe(no_mangle)]
pub extern "C" fn nc_fixture_refuse_next_stage() {
    REFUSE_NEXT_STAGE.store(true, Ordering::Relaxed);
}

const _: Negotiate = nc_negotiate_v1;
const _: FixtureEntry = nc_fixture_abs_v1;
const _: BlobCopy = nc_blob_copy_v1;
const _: BlobRelease = nc_blob_release_v1;
