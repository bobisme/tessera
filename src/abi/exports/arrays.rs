use super::*;
use crate::array_view::{ViewError, validate_layout};
use crate::composite::Program;
use std::collections::HashMap;
use std::ops::Range;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{LazyLock, Mutex, MutexGuard};

enum CallError {
    Abi(u32),
    Checked(u32, &'static str),
    Execution(ExecutionFailure),
}

impl CallError {
    fn status(self) -> Status {
        match self {
            Self::Abi(code) => Status {
                tag: STATUS_ABI_ERROR,
                code,
                ..Status::OK
            },
            Self::Checked(code, message) => Status {
                tag: STATUS_CHECKED_FAILURE,
                code,
                message: Diagnostic::from_text(message),
                ..Status::OK
            },
            Self::Execution(failure) => Status::checked_failure(&failure),
        }
    }
}

impl From<u32> for CallError {
    fn from(code: u32) -> Self {
        Self::Abi(code)
    }
}

fn contained(call: impl FnOnce() -> Result<(), CallError>) -> Status {
    match catch_unwind(AssertUnwindSafe(call)) {
        Ok(Ok(())) => Status::OK,
        Ok(Err(error)) => error.status(),
        Err(payload) => {
            // A custom panic payload may itself panic when dropped.
            if payload.is::<&str>() || payload.is::<String>() {
                drop(payload);
            } else {
                std::mem::forget(payload);
            }
            CallError::Checked(FAILURE_HOST_ABORT, "panic in Tessera ABI array call").status()
        }
    }
}

fn byte_range(address: usize, len: usize, alignment: usize) -> Result<Range<usize>, u32> {
    if len == 0 {
        return Ok(0..0);
    }
    if address == 0 || !address.is_multiple_of(alignment) {
        return Err(BAD_POINTER);
    }
    if len > isize::MAX as usize {
        return Err(BAD_SIZE);
    }
    let end = address.checked_add(len).ok_or(BAD_SIZE)?;
    Ok(address..end)
}

fn disjoint(output: &Range<usize>, input: &Range<usize>) -> Result<(), u32> {
    if !output.is_empty() && output.start < input.end && input.start < output.end {
        Err(OVERLAP)
    } else {
        Ok(())
    }
}

unsafe fn request(descriptor: *const c_void, accessible_size: usize) -> Result<Range<usize>, u32> {
    let bytes = byte_range(descriptor.addr(), accessible_size, 1)?;
    // SAFETY: the caller guarantees readable metadata once the byte checks pass.
    match unsafe { negotiate(descriptor, accessible_size, FEATURE_ARRAY) } {
        ABI_OK => Ok(bytes),
        error => Err(error),
    }
}

struct Input {
    array: Array,
    count: usize,
    record: Range<usize>,
    backing: Range<usize>,
}

impl Input {
    unsafe fn read(input: *const Array) -> Result<Self, u32> {
        let record = byte_range(input.addr(), size_of::<Array>(), 1)?;
        // SAFETY: the caller guarantees a readable initialized record.
        let array = unsafe { input.read_unaligned() };
        let rank = array.rank as usize;
        if rank > ARRAY_RANK_MAX {
            return Err(BAD_LAYOUT);
        }
        let width = match array.kind {
            KIND_I8 | KIND_U8 | KIND_BOOL => 1,
            KIND_I16 | KIND_U16 => 2,
            KIND_I32 | KIND_U32 | KIND_F32 => 4,
            KIND_I64 | KIND_U64 | KIND_F64 => 8,
            _ => return Err(BAD_KIND),
        };
        let shape = &array.shape[..rank];
        let strides = &array.strides[..rank];
        validate_layout(array.byte_len / width, 0, shape, strides).map_err(
            |error| match error {
                ViewError::Bounds | ViewError::Overflow | ViewError::ElementLimit(_) => BAD_SIZE,
                _ => BAD_LAYOUT,
            },
        )?;

        // The native ABI accepts only canonical row-major layouts, including
        // singleton and zero extents. The shared validator also admits views.
        let mut count = 1usize;
        for (&extent, &stride) in shape.iter().zip(strides).rev() {
            if stride != count {
                return Err(BAD_LAYOUT);
            }
            count = count.checked_mul(extent).ok_or(BAD_SIZE)?;
        }
        let backing = byte_range(array.data.addr(), array.byte_len, width)?;
        Ok(Self {
            array,
            count,
            record,
            backing,
        })
    }

    fn matrix_shape(&self) -> Result<[usize; 2], u32> {
        if self.array.kind != KIND_F32 {
            return Err(BAD_KIND);
        }
        if self.array.rank != 2 {
            return Err(BAD_LAYOUT);
        }
        Ok([self.array.shape[0], self.array.shape[1]])
    }
}

fn output_range(output: *mut c_void, capacity: usize, count: usize) -> Result<Range<usize>, u32> {
    if capacity < count.checked_mul(size_of::<f32>()).ok_or(BAD_SIZE)? {
        return Err(BAD_SIZE);
    }
    byte_range(output.addr(), capacity, align_of::<f32>())
}

fn reserve_exact<T>(buffer: &mut Vec<T>, count: usize) -> Result<(), CallError> {
    buffer.try_reserve_exact(count).map_err(|_| {
        CallError::Checked(
            FAILURE_RESOURCE_LIMIT,
            "allocator refused Tessera ABI output",
        )
    })
}

type Evaluate = fn(&[f32], [usize; 2], &mut Vec<f32>) -> Result<(), CallError>;

fn double(values: &[f32], shape: [usize; 2], output: &mut Vec<f32>) -> Result<(), CallError> {
    let linked = crate::modules::Project::from_stdin(include_str!("double.tes").to_owned())
        .and_then(|project| project.link())
        .map_err(|failure| CallError::Execution(failure.into()))?;
    let program = Program::parse_with_failure(&linked.source)
        .map_err(|failure| CallError::Execution(linked.execution_failure(failure)))?;
    let [m, n] = shape;
    let results = program
        .f32_output_views(values, &format!("m={m},n={n}"))
        .map_err(|failure| CallError::Execution(linked.execution_failure(failure)))?;
    let [result] = results.as_slice() else {
        return Err(CallError::Checked(
            FAILURE_DIAGNOSTIC,
            "embedded entry must return one F32 matrix",
        ));
    };
    if result.view.shape() != shape {
        return Err(CallError::Checked(
            FAILURE_DIAGNOSTIC,
            "embedded entry returned an unexpected matrix shape",
        ));
    }
    output.extend(result.view.iter().copied());
    Ok(())
}

unsafe fn evaluate(
    input: &Input,
    shape: [usize; 2],
    evaluate_entry: Evaluate,
) -> Result<Vec<f32>, CallError> {
    let values: &[f32] = if input.count == 0 {
        &[]
    } else {
        // SAFETY: matrix_shape checked the kind, Input::read checked the
        // initialized span and alignment, and the caller keeps it stable.
        unsafe { std::slice::from_raw_parts(input.array.data.cast(), input.count) }
    };
    if !values.iter().all(|value| value.is_finite()) {
        return Err(NONFINITE.into());
    }
    let mut output = Vec::new();
    reserve_exact(&mut output, input.count)?;
    evaluate_entry(values, shape, &mut output)?;
    if output.len() != input.count {
        return Err(CallError::Checked(
            FAILURE_DIAGNOSTIC,
            "Tessera ABI entry returned an unexpected element count",
        ));
    }
    if !output.iter().all(|value| value.is_finite()) {
        return Err(CallError::Checked(
            FAILURE_ARITHMETIC,
            "Tessera ABI entry returned a non-finite result",
        ));
    }
    Ok(output)
}

#[derive(Default)]
struct OwnedBuffers {
    last_handle: u64,
    buffers: HashMap<u64, Vec<f32>>,
}

static OWNED: LazyLock<Mutex<OwnedBuffers>> = LazyLock::new(Mutex::default);

fn owned() -> Result<MutexGuard<'static, OwnedBuffers>, CallError> {
    OWNED.lock().map_err(|_| {
        CallError::Checked(
            FAILURE_HOST_ABORT,
            "Tessera ABI ownership registry poisoned",
        )
    })
}

impl OwnedBuffers {
    fn insert(&mut self, output: Vec<f32>) -> Result<u64, CallError> {
        let handle = self.last_handle.checked_add(1).ok_or(CallError::Checked(
            FAILURE_RESOURCE_LIMIT,
            "Tessera ABI handle space exhausted",
        ))?;
        self.buffers.try_reserve(1).map_err(|_| {
            CallError::Checked(
                FAILURE_RESOURCE_LIMIT,
                "allocator refused Tessera ABI handle",
            )
        })?;
        self.buffers.insert(handle, output);
        self.last_handle = handle;
        Ok(handle)
    }
}

/// Check metadata only; the data pointer is never dereferenced.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tessera_abi_validate_array(
    descriptor: *const c_void,
    accessible_size: usize,
    input: *const Array,
) -> u32 {
    // SAFETY: the caller guarantees readable request and array records.
    unsafe { request(descriptor, accessible_size).and_then(|_| Input::read(input)) }
        .map_or_else(|error| error, |_| ABI_OK)
}

enum Destination {
    Buffer(*mut c_void, usize),
    Owned(*mut u64),
}

unsafe fn invoke(
    descriptor: *const c_void,
    accessible_size: usize,
    input: *const Array,
    destination: Destination,
    evaluate_entry: Evaluate,
) -> Status {
    contained(|| {
        // SAFETY: the caller supplies readable records and initialized payload.
        let request = unsafe { request(descriptor, accessible_size) }?;
        let input = unsafe { Input::read(input) }?;
        let shape = input.matrix_shape()?;
        let output = match destination {
            Destination::Buffer(output, capacity) => output_range(output, capacity, input.count),
            Destination::Owned(handle) => {
                byte_range(handle.addr(), size_of::<u64>(), align_of::<u64>())
            }
        }?;
        for read in [&request, &input.record, &input.backing] {
            disjoint(&output, read)?;
        }

        // SAFETY: the input payload stays alive and stable; the destination
        // cannot overlap it or either metadata record.
        let values = unsafe { evaluate(&input, shape, evaluate_entry) }?;
        match destination {
            Destination::Buffer(output, _) if !values.is_empty() => {
                // SAFETY: the caller guarantees writable storage; the range
                // checks above cover the full result. `values` is private.
                unsafe {
                    values
                        .as_ptr()
                        .copy_to_nonoverlapping(output.cast(), values.len())
                };
            }
            Destination::Buffer(..) => {}
            Destination::Owned(handle) => {
                let token = owned()?.insert(values)?;
                // SAFETY: the caller supplies a writable handle slot, checked
                // above for alignment and overlap, and the token is live.
                unsafe { handle.write(token) };
            }
        }
        Ok(())
    })
}

/// Run the embedded F32 matrix entry. The caller keeps input storage stable
/// and provides writable output storage for the declared byte capacity.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tessera_abi_double_into(
    descriptor: *const c_void,
    accessible_size: usize,
    input: *const Array,
    output: *mut c_void,
    output_capacity: usize,
) -> Status {
    // SAFETY: the caller provides the storage documented by `invoke`.
    unsafe {
        invoke(
            descriptor,
            accessible_size,
            input,
            Destination::Buffer(output, output_capacity),
            double,
        )
    }
}

/// Run the same entry and write one opaque token to the caller's handle slot.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tessera_abi_double_owned(
    descriptor: *const c_void,
    accessible_size: usize,
    input: *const Array,
    handle: *mut u64,
) -> Status {
    // SAFETY: the caller provides the storage documented by `invoke`.
    unsafe {
        invoke(
            descriptor,
            accessible_size,
            input,
            Destination::Owned(handle),
            double,
        )
    }
}

/// Copy a live owned result to caller storage without consuming the token.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tessera_abi_owned_copy(
    descriptor: *const c_void,
    accessible_size: usize,
    handle: u64,
    output: *mut c_void,
    output_capacity: usize,
) -> Status {
    contained(|| {
        // SAFETY: the caller guarantees readable request metadata.
        let request = unsafe { request(descriptor, accessible_size) }?;
        let owned = owned()?;
        let values = owned.buffers.get(&handle).ok_or(BAD_HANDLE)?;
        let memory = output_range(output, output_capacity, values.len())?;
        disjoint(&memory, &request)?;
        if !values.is_empty() {
            // SAFETY: the caller guarantees writable storage; the registry
            // lock prevents release during copy, and the vector is private.
            unsafe {
                values
                    .as_ptr()
                    .copy_to_nonoverlapping(output.cast(), values.len())
            };
        }
        Ok(())
    })
}

/// Release a live token once, using the allocator that created its buffer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tessera_abi_owned_release(
    descriptor: *const c_void,
    accessible_size: usize,
    handle: u64,
) -> Status {
    contained(|| {
        // SAFETY: the caller guarantees readable request metadata.
        unsafe { request(descriptor, accessible_size) }?;
        let values = owned()?.buffers.remove(&handle).ok_or(BAD_HANDLE)?;
        drop(values);
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn panics_and_failed_allocations_leave_both_destinations_untouched() {
        static REQUEST: Descriptor = Descriptor {
            major: ABI_MAJOR,
            descriptor_size: size_of::<Descriptor>() as u32,
            required_features: FEATURE_ARRAY,
            byte_order: LITTLE_ENDIAN,
            pointer_bits: 64,
            size_bits: 64,
            reserved: [0; 5],
        };

        fn panic_after_write(
            _: &[f32],
            _: [usize; 2],
            output: &mut Vec<f32>,
        ) -> Result<(), CallError> {
            output.push(123.0);
            panic!("injected evaluator panic");
        }

        fn allocation_failure(
            _: &[f32],
            _: [usize; 2],
            output: &mut Vec<f32>,
        ) -> Result<(), CallError> {
            output.push(123.0);
            reserve_exact(output, usize::MAX)
        }

        let data = [1.0f32];
        let input = Array {
            data: data.as_ptr().cast(),
            byte_len: size_of_val(&data),
            kind: KIND_F32,
            rank: 2,
            shape: [1, 1, 0, 0, 0, 0, 0, 0],
            strides: [1, 1, 0, 0, 0, 0, 0, 0],
        };
        for (evaluate, code) in [
            (panic_after_write as Evaluate, FAILURE_HOST_ABORT),
            (allocation_failure as Evaluate, FAILURE_RESOURCE_LIMIT),
        ] {
            let mut output = [-1.0f32];
            let mut handle = 0;
            for destination in [
                Destination::Buffer(output.as_mut_ptr().cast(), size_of_val(&output)),
                Destination::Owned(&mut handle),
            ] {
                // SAFETY: all pointers refer to live, disjoint test storage.
                let status = unsafe {
                    invoke(
                        (&raw const REQUEST).cast(),
                        size_of::<Descriptor>(),
                        &input,
                        destination,
                        evaluate,
                    )
                };
                assert_eq!((status.tag, status.code), (STATUS_CHECKED_FAILURE, code));
                assert_eq!(status.validate(), ABI_OK);
            }
            assert_eq!(output, [-1.0]);
            assert_eq!(handle, 0);
        }
    }
}
