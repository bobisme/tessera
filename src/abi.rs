//! Versioned C ABI for first-order native boundaries.

use crate::{ExecutionFailure, FailureClass, SourceSpan};
use std::fmt::Write;
use std::mem::{align_of, offset_of, size_of};

pub mod providers;

const SUPPORTED: bool = cfg!(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_env = "gnu",
    target_endian = "little",
    target_pointer_width = "64"
));

// Record fields, numeric tags and C declarations share the same schema.
macro_rules! wire_schema {
    (
        $(const $name:ident: $ty:ty = $value:expr;)*
        $(
            struct $record:ident => $c_name:ident {
                $($field:ident: $field_type:ty => $c_type:tt $([$count:expr])?,)*
            }
        )*
    ) => {
        $(pub const $name: $ty = $value;)*
        $(
            #[repr(C)]
            #[derive(Clone, Copy, Debug, PartialEq, Eq)]
            pub struct $record {
                $(pub $field: $field_type,)*
            }
        )*

        fn write_schema(header: &mut String) {
            $(writeln!(header, "#define TESSERA_{} {}", stringify!($name), $name).unwrap();)*
            $(
                writeln!(header, "\ntypedef struct {{").unwrap();
                $(
                    writeln!(
                        header,
                        "    {} {}{};",
                        wire_schema!(@type $c_type),
                        stringify!($field),
                        wire_schema!(@array $($count)?)
                    ).unwrap();
                )*
                writeln!(header, "}} {};", stringify!($c_name)).unwrap();
                let name = stringify!($c_name);
                let size = size_of::<$record>();
                let align = align_of::<$record>();
                writeln!(header, "_Static_assert(sizeof({name}) == {size}, \"{name} size\");").unwrap();
                writeln!(header, "_Static_assert(_Alignof({name}) == {align}, \"{name} alignment\");").unwrap();
                $(
                    let field = stringify!($field);
                    let offset = offset_of!($record, $field);
                    writeln!(
                        header,
                        "_Static_assert(offsetof({name}, {field}) == {offset}, \"{name}.{field} offset\");"
                    ).unwrap();
                )*
            )*
        }
    };
    (@type $name:ident) => { stringify!($name) };
    (@type $name:literal) => { $name };
    (@array $count:expr) => { format!("[{}]", $count) };
    (@array) => { "" };
}

wire_schema! {
    const ABI_MAJOR: u32 = 1;
    const LITTLE_ENDIAN: u8 = 1;
    const FEATURE_SCALAR: u64 = 1;
    const FEATURE_UTF8: u64 = 2;
    const FEATURE_STATUS: u64 = 4;
    const FEATURE_ARRAY: u64 = 8;
    const FEATURES: u64 = FEATURE_SCALAR | FEATURE_UTF8 | FEATURE_STATUS | FEATURE_ARRAY;

    const ABI_OK: u32 = 0;
    const BAD_SIZE: u32 = 1;
    const BAD_VERSION: u32 = 2;
    const BAD_TARGET: u32 = 3;
    const BAD_FEATURES: u32 = 4;
    const BAD_KIND: u32 = 5;
    const BAD_RANGE: u32 = 6;
    const BAD_POLICY: u32 = 7;
    const NONFINITE: u32 = 8;
    const BAD_POINTER: u32 = 9;
    const BAD_UTF8: u32 = 10;
    const BAD_STATUS: u32 = 11;
    const BAD_LAYOUT: u32 = 12;
    const OVERLAP: u32 = 13;
    const BAD_HANDLE: u32 = 14;

    const KIND_I8: u32 = 1;
    const KIND_I16: u32 = 2;
    const KIND_I32: u32 = 3;
    const KIND_I64: u32 = 4;
    const KIND_U8: u32 = 5;
    const KIND_U16: u32 = 6;
    const KIND_U32: u32 = 7;
    const KIND_U64: u32 = 8;
    const KIND_BOOL: u32 = 9;
    const KIND_F32: u32 = 10;
    const KIND_F64: u32 = 11;
    const POLICY_NONE: u32 = 0;
    const POLICY_FINITE: u32 = 1;
    const POLICY_IEEE: u32 = 2;

    const STATUS_OK: u32 = 0;
    const STATUS_ABI_ERROR: u32 = 1;
    const STATUS_CHECKED_FAILURE: u32 = 2;
    const STATUS_ERR: u32 = 3;
    const FAILURE_UNSUPPORTED_TARGET: u32 = 1;
    const FAILURE_RESOURCE_LIMIT: u32 = 2;
    const FAILURE_ARITHMETIC: u32 = 3;
    const FAILURE_BOUNDS: u32 = 4;
    const FAILURE_PREDICATE_EVALUATION: u32 = 5;
    const FAILURE_PRECONDITION: u32 = 6;
    const FAILURE_POSTCONDITION: u32 = 7;
    const FAILURE_HOST_ABORT: u32 = 8;
    const FAILURE_MISSING_IMPLEMENTATION: u32 = 9;
    const FAILURE_DIAGNOSTIC: u32 = 10;
    const DIAGNOSTIC_BYTES: usize = 192;
    const ARRAY_RANK_MAX: usize = 8;

    struct Descriptor => TesseraAbiDescriptor {
        major: u32 => uint32_t,
        descriptor_size: u32 => uint32_t,
        required_features: u64 => uint64_t,
        byte_order: u8 => uint8_t,
        pointer_bits: u8 => uint8_t,
        size_bits: u8 => uint8_t,
        reserved: [u8; 5] => uint8_t[5],
    }
    struct Scalar => TesseraAbiScalar {
        kind: u32 => uint32_t,
        reserved: u32 => uint32_t,
        bits: u64 => uint64_t,
    }
    struct Diagnostic => TesseraAbiDiagnostic {
        len: u32 => uint32_t,
        truncated: u32 => uint32_t,
        bytes: [u8; DIAGNOSTIC_BYTES] => uint8_t[DIAGNOSTIC_BYTES],
    }
    struct Origin => TesseraAbiOrigin {
        line: u64 => uint64_t,
        start: u64 => uint64_t,
        end: u64 => uint64_t,
        file: Diagnostic => TesseraAbiDiagnostic,
    }
    struct Status => TesseraAbiStatus {
        tag: u32 => uint32_t,
        code: u32 => uint32_t,
        operation: Diagnostic => TesseraAbiDiagnostic,
        message: Diagnostic => TesseraAbiDiagnostic,
        declaration: Origin => TesseraAbiOrigin,
        call: Origin => TesseraAbiOrigin,
    }
    struct Array => TesseraAbiArray {
        data: *const std::ffi::c_void => "const void *",
        byte_len: usize => size_t,
        kind: u32 => uint32_t,
        rank: u32 => uint32_t,
        shape: [usize; ARRAY_RANK_MAX] => size_t[ARRAY_RANK_MAX],
        strides: [usize; ARRAY_RANK_MAX] => size_t[ARRAY_RANK_MAX],
    }
}

/// Generate the C11 header for this build's target.
pub fn header() -> Result<String, &'static str> {
    if !SUPPORTED {
        return Err("C ABI v1 is supported on x86-64 GNU/Linux only");
    }
    let mut header = String::from(
        "/* Generated by tessera abi header. */\n\
         #ifndef TESSERA_ABI_H\n#define TESSERA_ABI_H\n\
         #include <features.h>\n#include <stddef.h>\n#include <stdint.h>\n\
         #if !defined(__linux__) || !defined(__x86_64__) || !defined(__GLIBC__) \\\n\
         \x20   || !defined(__BYTE_ORDER__) || __BYTE_ORDER__ != __ORDER_LITTLE_ENDIAN__\n\
         #error Tessera ABI v1 requires little-endian x86-64 GNU/Linux\n\
         #endif\n\
         _Static_assert(sizeof(void *) == 8 && sizeof(size_t) == 8, \"Tessera ABI requires 64-bit pointers and size_t\");\n",
    );
    write_schema(&mut header);
    header.push_str(
        "\n#define TESSERA_ABI_DESCRIPTOR_INIT(features) \\\n\
         \x20   { TESSERA_ABI_MAJOR, sizeof(TesseraAbiDescriptor), (features), TESSERA_LITTLE_ENDIAN, 64, 64, {0} }\n\
         \nuint32_t tessera_abi_negotiate(const void *descriptor, size_t accessible_size);\n\
         uint32_t tessera_abi_validate_scalar(const void *descriptor, size_t accessible_size,\n\
         \x20   TesseraAbiScalar value, uint32_t expected_kind, uint32_t policy);\n\
         uint32_t tessera_abi_validate_utf8(const void *descriptor, size_t accessible_size,\n\
         \x20   const uint8_t *data, size_t len);\n\
         uint32_t tessera_abi_validate_status(const void *descriptor, size_t accessible_size,\n\
         \x20   const TesseraAbiStatus *status);\n\
         uint32_t tessera_abi_validate_array(const void *descriptor, size_t accessible_size,\n\
         \x20   const TesseraAbiArray *input);\n\
         TesseraAbiStatus tessera_abi_double_into(const void *descriptor, size_t accessible_size,\n\
         \x20   const TesseraAbiArray *input, void *output, size_t output_capacity);\n\
         TesseraAbiStatus tessera_abi_double_owned(const void *descriptor, size_t accessible_size,\n\
         \x20   const TesseraAbiArray *input, uint64_t *handle);\n\
         TesseraAbiStatus tessera_abi_owned_copy(const void *descriptor, size_t accessible_size,\n\
         \x20   uint64_t handle, void *output, size_t output_capacity);\n\
         TesseraAbiStatus tessera_abi_owned_release(const void *descriptor, size_t accessible_size,\n\
         \x20   uint64_t handle);\n\
         \n/* A reviewed wall-clock provider exports this symbol from its own library. */\n\
         TesseraAbiStatus tessera_provider_wall_now_v1(const TesseraAbiDescriptor *request,\n\
         \x20   size_t accessible_size, TesseraAbiScalar *output);\n\
         #endif\n",
    );
    Ok(header)
}

impl Scalar {
    /// Apply the same validation to inbound and outbound values.
    pub fn validate(self, expected_kind: u32, policy: u32) -> u32 {
        if self.kind != expected_kind {
            return BAD_KIND;
        }
        if self.reserved != 0 {
            return BAD_RANGE;
        }
        let finite = match self.kind {
            KIND_F32 if self.bits <= u32::MAX.into() => {
                Some(f32::from_bits(self.bits as u32).is_finite())
            }
            KIND_F32 => return BAD_RANGE,
            KIND_F64 => Some(f64::from_bits(self.bits).is_finite()),
            _ => None,
        };
        if let Some(finite) = finite {
            return match policy {
                POLICY_IEEE => ABI_OK,
                POLICY_FINITE if finite => ABI_OK,
                POLICY_FINITE => NONFINITE,
                _ => BAD_POLICY,
            };
        }
        let in_range = match self.kind {
            KIND_I8 => i8::try_from(self.bits as i64).is_ok(),
            KIND_I16 => i16::try_from(self.bits as i64).is_ok(),
            KIND_I32 => i32::try_from(self.bits as i64).is_ok(),
            KIND_U8 => u8::try_from(self.bits).is_ok(),
            KIND_U16 => u16::try_from(self.bits).is_ok(),
            KIND_U32 => u32::try_from(self.bits).is_ok(),
            KIND_I64 | KIND_U64 => true,
            KIND_BOOL => self.bits <= 1,
            _ => return BAD_KIND,
        };
        if policy != POLICY_NONE {
            BAD_POLICY
        } else if !in_range {
            BAD_RANGE
        } else {
            ABI_OK
        }
    }
}

impl Diagnostic {
    const EMPTY: Self = Self {
        len: 0,
        truncated: 0,
        bytes: [0; DIAGNOSTIC_BYTES],
    };

    fn from_text(text: &str) -> Self {
        let len = text.floor_char_boundary(DIAGNOSTIC_BYTES);
        let mut field = Self {
            len: len as u32,
            truncated: u32::from(len < text.len()),
            ..Self::EMPTY
        };
        field.bytes[..len].copy_from_slice(&text.as_bytes()[..len]);
        field
    }

    fn valid(&self) -> bool {
        self.truncated <= 1
            && (self.truncated == 0 || self.len as usize >= DIAGNOSTIC_BYTES - 3)
            && self
                .bytes
                .get(..self.len as usize)
                .is_some_and(|bytes| std::str::from_utf8(bytes).is_ok())
    }
}

impl Origin {
    const ABSENT: Self = Self {
        line: 0,
        start: 0,
        end: 0,
        file: Diagnostic::EMPTY,
    };

    fn from_span(span: Option<&SourceSpan>) -> Self {
        let Some(span) = span else {
            return Self::ABSENT;
        };
        if span.line == 0 || span.start > span.end {
            return Self::ABSENT;
        }
        Self {
            line: span.line as u64,
            start: span.start as u64,
            end: span.end as u64,
            file: span.file.as_ref().map_or(Diagnostic::EMPTY, |file| {
                Diagnostic::from_text(&file.to_string_lossy())
            }),
        }
    }

    fn valid(&self) -> bool {
        if self.line == 0 {
            self.start == 0 && self.end == 0 && self.file.len == 0 && self.file.truncated == 0
        } else {
            self.start <= self.end && self.file.valid()
        }
    }
}

impl Status {
    pub const OK: Self = Self {
        tag: STATUS_OK,
        code: 0,
        operation: Diagnostic::EMPTY,
        message: Diagnostic::EMPTY,
        declaration: Origin::ABSENT,
        call: Origin::ABSENT,
    };

    pub fn language_err(code: u32, message: &str) -> Self {
        Self {
            tag: STATUS_ERR,
            code,
            message: Diagnostic::from_text(message),
            ..Self::OK
        }
    }

    pub fn checked_failure(failure: &ExecutionFailure) -> Self {
        let code = match failure.class {
            FailureClass::UnsupportedTarget | FailureClass::MissingProvider => {
                FAILURE_UNSUPPORTED_TARGET
            }
            FailureClass::ResourceLimit => FAILURE_RESOURCE_LIMIT,
            FailureClass::Arithmetic => FAILURE_ARITHMETIC,
            FailureClass::Bounds => FAILURE_BOUNDS,
            FailureClass::PredicateEvaluation => FAILURE_PREDICATE_EVALUATION,
            FailureClass::Precondition => FAILURE_PRECONDITION,
            FailureClass::Postcondition => FAILURE_POSTCONDITION,
            FailureClass::HostAbort => FAILURE_HOST_ABORT,
            FailureClass::MissingImplementation => FAILURE_MISSING_IMPLEMENTATION,
            // ABI v1 has no provider dispatch or dedicated host-operation code.
            FailureClass::Diagnostic
            | FailureClass::HostOperation
            | FailureClass::ReturnedError => FAILURE_DIAGNOSTIC,
        };
        Self {
            tag: STATUS_CHECKED_FAILURE,
            code,
            operation: Diagnostic::from_text(failure.operation.as_deref().unwrap_or("")),
            message: Diagnostic::from_text(&failure.message),
            declaration: Origin::from_span(failure.declaration.as_deref()),
            call: Origin::from_span(failure.call.as_deref()),
        }
    }

    pub fn validate(&self) -> u32 {
        let valid_tag = match self.tag {
            STATUS_OK => {
                self.code == 0
                    && self.operation.len == 0
                    && self.message.len == 0
                    && self.declaration.line == 0
                    && self.call.line == 0
            }
            STATUS_ABI_ERROR => (BAD_SIZE..=BAD_HANDLE).contains(&self.code),
            STATUS_CHECKED_FAILURE => {
                (FAILURE_UNSUPPORTED_TARGET..=FAILURE_DIAGNOSTIC).contains(&self.code)
            }
            STATUS_ERR => true,
            _ => false,
        };
        if valid_tag
            && self.operation.valid()
            && self.message.valid()
            && self.declaration.valid()
            && self.call.valid()
        {
            ABI_OK
        } else {
            BAD_STATUS
        }
    }
}

#[cfg(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_env = "gnu",
    target_endian = "little",
    target_pointer_width = "64"
))]
mod exports;
