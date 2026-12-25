//! The launcher images that `tessera` contains, so that a native build needs no
//! runtime package. `build.rs` makes them from `runtime/native_cpu`.

/// One launcher, which `--linker builtin` finishes for a program.
pub struct Image {
    pub component: &'static str,
    pub data: &'static [u8],
    /// The SHA-256 that the image had when it was made.
    pub sha256: &'static str,
}

// `IMAGES`: every image, or none for a target without native builds.
include!(concat!(env!("OUT_DIR"), "/images.rs"));
