//! Independent Rust declarations for the v1 C header. No Rust-library
//! layout, generated declarations, or private Tessera types cross the call.
use std::{
    ffi::c_void,
    mem::{align_of, offset_of, size_of},
};

#[cfg(not(all(
    target_arch = "x86_64",
    target_os = "linux",
    target_env = "gnu",
    target_endian = "little",
    target_pointer_width = "64"
)))]
compile_error!("ABI fixture requires little-endian x86-64 GNU/Linux");

pub const OK: u32 = 0;
pub const CHECKED: u32 = 1;
pub const ABI_ERROR: u32 = 2;
pub const ABORT: u32 = 3;

pub const BAD_SIZE: u32 = 1;
pub const BAD_VERSION: u32 = 2;
pub const BAD_TARGET: u32 = 3;
pub const BAD_FEATURES: u32 = 4;
pub const BAD_POINTER: u32 = 5;
pub const BAD_LAYOUT: u32 = 6;
pub const BAD_VALUE: u32 = 7;
pub const OVERLAP: u32 = 8;
pub const SHORT_BUFFER: u32 = 9;
pub const BAD_HANDLE: u32 = 10;
pub const INTERNAL: u32 = 11;

pub const INTO: u32 = 0;
pub const OWNED: u32 = 1;
pub const I64: u32 = 1;
pub const F32: u32 = 2;
pub const F64: u32 = 3;
pub const BOOL: u32 = 4;
pub const UTF8: u32 = 1;
pub const BYTES: u32 = 2;
pub const BASE: u64 = 1;
pub const ARRAY: u64 = 2;
pub const TEXT: u64 = 4;
pub const SCALAR: u64 = 8;
pub const OWNED_RESULT: u64 = 16;
pub const FIXTURE_REQUIRED: u64 = BASE | ARRAY | TEXT | SCALAR;
pub const SUPPORTED: u64 = FIXTURE_REQUIRED | OWNED_RESULT;
pub const RANK_MAX: usize = 8;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Request {
    pub size: u32,
    pub major: u16,
    pub minimum_minor: u16,
    pub byte_order: u8,
    pub pointer_bits: u8,
    pub size_bits: u8,
    pub reserved: [u8; 5],
    pub required_features: u64,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Array {
    pub data: *const c_void,
    pub bytes: u64,
    pub offset: u64,
    pub kind: u32,
    pub rank: u32,
    pub shape: [u64; RANK_MAX],
    pub strides: [u64; RANK_MAX],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Text {
    pub data: *const u8,
    pub len: u64,
    pub kind: u32,
    pub reserved: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Scalar {
    pub bits: u64,
    pub kind: u32,
    pub reserved: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Destination {
    pub data: *mut c_void,
    pub capacity: u64,
    pub mode: u32,
    pub reserved: u32,
}

#[repr(C)]
#[derive(Default)]
pub struct Reply {
    pub code: u32,
    pub detail: u32,
    pub result_len: u64,
    pub result_owner: u64,
    pub diagnostic_len: u64,
    pub diagnostic_owner: u64,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct FixtureArgs {
    pub array: Array,
    pub label: Text,
    pub probe: Scalar,
}

pub type Negotiate = unsafe extern "C" fn(*const c_void, u64) -> u32;
pub type FixtureEntry =
    unsafe extern "C" fn(*const c_void, u64, *const FixtureArgs, *const Destination) -> Reply;
pub type BlobCopy = unsafe extern "C" fn(u64, *mut c_void, u64) -> u32;
pub type BlobRelease = extern "C" fn(u64) -> u32;

const _: () = {
    assert!(size_of::<Request>() == 24 && align_of::<Request>() == 8);
    assert!(offset_of!(Request, required_features) == 16);
    assert!(size_of::<Array>() == 160 && align_of::<Array>() == 8);
    assert!(offset_of!(Array, offset) == 16 && offset_of!(Array, kind) == 24);
    assert!(offset_of!(Array, rank) == 28 && offset_of!(Array, shape) == 32);
    assert!(offset_of!(Array, strides) == 96);
    assert!(size_of::<Text>() == 24 && offset_of!(Text, kind) == 16);
    assert!(size_of::<Scalar>() == 16 && offset_of!(Scalar, kind) == 8);
    assert!(size_of::<Destination>() == 24 && offset_of!(Destination, mode) == 16);
    assert!(size_of::<Reply>() == 40 && align_of::<Reply>() == 8);
    assert!(offset_of!(Reply, result_len) == 8 && offset_of!(Reply, result_owner) == 16);
    assert!(offset_of!(Reply, diagnostic_len) == 24 && offset_of!(Reply, diagnostic_owner) == 32);
    assert!(size_of::<FixtureArgs>() == 200 && offset_of!(FixtureArgs, label) == 160);
    assert!(offset_of!(FixtureArgs, probe) == 184);
};
