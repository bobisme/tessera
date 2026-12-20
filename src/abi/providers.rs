//! Explicitly admitted first-order native providers and their simulation bindings.

use crate::{ExecutionFailure, FailureClass};
use blake3::{Hash, Hasher};
use serde::Deserialize;

const ADAPTER: &[u8] = b"tessera_provider_wall_now_v1";

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Simulation {
    Unmodeled,
    VirtualWallV1,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    abi_major: u32,
    symbol: String,
    library_digest: String,
    effects: Vec<String>,
    lifetime: String,
    threading: String,
    numeric: String,
    trust: String,
    callbacks: bool,
    simulation: Simulation,
}

/// A validated manifest for substituting a provider for the ordered
/// interpreter's `std.time.wallNow`. Parsing does not approve native code.
#[derive(Clone, Debug)]
pub struct WallImport {
    manifest: Hash,
    library: Hash,
    virtual_wall: bool,
}

fn failure(class: FailureClass, message: impl Into<String>) -> ExecutionFailure {
    ExecutionFailure::new(class, "native.wall_provider", message)
}

impl WallImport {
    pub fn parse(source: &str) -> Result<Self, ExecutionFailure> {
        let spec: Manifest = toml::from_str(source).map_err(|error| {
            failure(
                FailureClass::Precondition,
                format!("invalid native provider manifest: {error}"),
            )
        })?;
        if spec.abi_major != super::ABI_MAJOR || spec.symbol.as_bytes() != ADAPTER {
            return Err(failure(
                FailureClass::UnsupportedTarget,
                "unsupported wall-provider ABI major or symbol",
            ));
        }
        if spec.effects != [crate::modules::Capability::WallClock.name()]
            || spec.lifetime != "call"
            || spec.threading != "same_thread"
            || spec.numeric != "unix_nanos_i64"
            || spec.trust != "reviewed_native"
            || spec.callbacks
        {
            return Err(failure(
                FailureClass::Precondition,
                "native wall provider requires time.wall, call lifetime, same_thread, unix_nanos_i64, reviewed_native and no callbacks",
            ));
        }
        let library = Hash::from_hex(spec.library_digest).map_err(|_| {
            failure(
                FailureClass::Precondition,
                "native provider library_digest must be a BLAKE3 digest",
            )
        })?;
        Ok(Self {
            manifest: blake3::hash(source.as_bytes()),
            library,
            virtual_wall: matches!(spec.simulation, Simulation::VirtualWallV1),
        })
    }

    /// Pin the reviewed manifest, exact library bytes, adapter and Tessera build.
    /// Supply the expected value independently of the manifest when loading.
    pub fn build_key(&self) -> Hash {
        let mut key = Hasher::new_derive_key("tessera native wall provider build v1");
        key.update(ADAPTER);
        key.update(env!("TESSERA_BUILD_ID").as_bytes());
        key.update(self.manifest.as_bytes());
        key.update(self.library.as_bytes());
        key.finalize()
    }

    /// Extend the caller's replay context (source, inputs and world configuration)
    /// with this provider's build and the selected model. Unmodeled imports
    /// cannot be replayed.
    pub fn replay_key(&self, context: Hash) -> Option<Hash> {
        self.virtual_wall.then(|| {
            let mut key = Hasher::new_derive_key("tessera virtual wall provider replay v1");
            key.update(self.build_key().as_bytes());
            key.update(context.as_bytes());
            key.finalize()
        })
    }

    pub(crate) fn has_virtual_wall(&self) -> bool {
        self.virtual_wall
    }
}

#[cfg(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_env = "gnu",
    target_endian = "little",
    target_pointer_width = "64"
))]
mod native;

#[cfg(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_env = "gnu",
    target_endian = "little",
    target_pointer_width = "64"
))]
pub use native::NativeWallClock;
