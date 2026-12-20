use super::{WallImport, failure};
use crate::abi::*;
use crate::modules::{Capability, EffectProvider, ProviderError, Timestamp};
use std::collections::HashSet;
use std::ffi::{CString, c_void};
use std::fs::File;
use std::os::fd::AsRawFd;
use std::path::Path;
use std::ptr::NonNull;
use std::sync::{LazyLock, Mutex};

type WallNow = unsafe extern "C" fn(*const Descriptor, usize, *mut Scalar) -> Status;

static ACTIVE: LazyLock<Mutex<HashSet<blake3::Hash>>> = LazyLock::new(Mutex::default);

struct Admission(blake3::Hash);

impl Admission {
    fn acquire(image: blake3::Hash) -> Result<Self, ExecutionFailure> {
        let mut active = ACTIVE
            .lock()
            .map_err(|_| load_error("provider admission is poisoned"))?;
        if !active.insert(image) {
            return Err(load_error("wall provider already loaded"));
        }
        Ok(Self(image))
    }
}

impl Drop for Admission {
    fn drop(&mut self) {
        if let Ok(mut active) = ACTIVE.lock() {
            active.remove(&self.0);
        }
    }
}

struct Library {
    handle: NonNull<c_void>,
    // Keep the loader's /proc/self/fd path unique for the handle's lifetime.
    _image: File,
    // Prevent two live bindings from calling shared C state on different threads.
    _admission: Admission,
}

impl Drop for Library {
    fn drop(&mut self) {
        // SAFETY: each successful dlopen is owned and closed by one Library.
        unsafe { libc::dlclose(self.handle.as_ptr()) };
    }
}

/// A reviewed wall-clock adapter loaded by the host. It stays on its creating
/// thread (the raw library handle is neither Send nor Sync).
pub struct NativeWallClock {
    _library: Library,
    wall_now: WallNow,
    build_key: blake3::Hash,
}

impl NativeWallClock {
    /// Load a specific operator-approved library. No package source path or
    /// environment-based provider discovery is used.
    ///
    /// # Safety
    ///
    /// The host must supply an independently approved key. It must trust the
    /// immutable library and all loader dependencies (including initializers,
    /// finalizers and symbol resolution) to honor the manifest and C ABI. It
    /// must not load or invoke the provider outside this admission mechanism.
    /// The provider must not retain pointers, unwind, call back, or perform
    /// undeclared effects. Loading arbitrary native code is not isolated.
    pub unsafe fn load(
        manifest: &WallImport,
        path: &Path,
        approved_key: blake3::Hash,
    ) -> Result<Self, ExecutionFailure> {
        let build_key = manifest.build_key();
        if approved_key != build_key {
            return Err(failure(
                FailureClass::Precondition,
                "native provider build is not approved",
            ));
        }
        let mut image = File::open(path).map_err(load_error)?;
        let digest = blake3::Hasher::new()
            .update_reader(&mut image)
            .map_err(load_error)?
            .finalize();
        if digest != manifest.library {
            return Err(failure(
                FailureClass::Precondition,
                "native provider library digest does not match manifest",
            ));
        }
        let admission = Admission::acquire(digest)?;
        let path = CString::new(format!("/proc/self/fd/{}", image.as_raw_fd()).as_bytes())
            .expect("numeric file descriptor path");
        // SAFETY: host attests to the identity, immutability and behavior of
        // the approved image and all its loader dependencies.
        let handle = unsafe { libc::dlopen(path.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) };
        let library = Library {
            handle: NonNull::new(handle).ok_or_else(|| load_error("dlopen failed"))?,
            _image: image,
            _admission: admission,
        };
        // SAFETY: handle is live; the approved ABI guarantees the symbol type.
        let symbol = unsafe {
            libc::dlsym(
                library.handle.as_ptr(),
                c"tessera_provider_wall_now_v1".as_ptr(),
            )
        };
        let symbol =
            NonNull::new(symbol).ok_or_else(|| load_error("missing wall-provider symbol"))?;
        // SAFETY: this platform represents C functions as pointer-sized
        // addresses. The trusted provider exports this exact signature.
        let wall_now = unsafe { std::mem::transmute::<*mut c_void, WallNow>(symbol.as_ptr()) };
        Ok(Self {
            _library: library,
            wall_now,
            build_key,
        })
    }

    pub fn build_key(&self) -> blake3::Hash {
        self.build_key
    }
}

fn load_error(error: impl std::fmt::Display) -> ExecutionFailure {
    failure(
        FailureClass::MissingProvider,
        format!("native wall provider could not be loaded: {error}"),
    )
}

impl EffectProvider for NativeWallClock {
    fn supports(&self, capability: Capability) -> bool {
        capability == Capability::WallClock
    }

    fn wall_now(&mut self) -> Result<Timestamp, ProviderError> {
        let request = Descriptor {
            major: ABI_MAJOR,
            descriptor_size: size_of::<Descriptor>() as u32,
            required_features: FEATURE_SCALAR | FEATURE_STATUS,
            byte_order: LITTLE_ENDIAN,
            pointer_bits: usize::BITS as u8,
            size_bits: usize::BITS as u8,
            reserved: [0; 5],
        };
        let mut output = Scalar {
            kind: 0,
            reserved: 0,
            bits: 0,
        };
        // SAFETY: the checked library is alive, the host attests to the ABI,
        // and the two records are initialized and live for the call.
        let status = unsafe { (self.wall_now)(&request, size_of::<Descriptor>(), &mut output) };
        if status.validate() != ABI_OK {
            return Err(failure(FailureClass::HostOperation, "invalid native status").into());
        }
        if status.tag != STATUS_OK {
            return Err(failure(
                FailureClass::HostOperation,
                format!(
                    "native wall provider failed: tag {}, code {}",
                    status.tag, status.code
                ),
            )
            .into());
        }
        if output.validate(KIND_I64, POLICY_NONE) != ABI_OK {
            return Err(
                failure(FailureClass::HostOperation, "invalid native wall timestamp").into(),
            );
        }
        Ok(Timestamp::from_unix_nanos(output.bits as i64))
    }
}
