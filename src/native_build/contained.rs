//! The runtime inside this binary: an image of each launcher
//! (`runtime/native_images`). It has no objects for other linkers and no LLVM.
use super::*;
#[cfg(feature = "native-images")]
use tessera_native_images::{IMAGES, Image};

#[cfg(not(feature = "native-images"))]
struct Image {
    component: &'static str,
    data: &'static [u8],
    sha256: &'static str,
}
#[cfg(not(feature = "native-images"))]
static IMAGES: &[Image] = &[];

const PACKAGE: &str = "--runtime-dir DIR and --runtime-requirement FILE";

/// Whether this runtime can serve a build, and with which linker.
pub(super) fn check(
    backend: Backend,
    linker: LinkerChoice,
) -> Result<LinkerChoice, ExecutionFailure> {
    if IMAGES.is_empty() {
        return Err(backend.unavailable(format!(
            "this tessera was compiled without the native-images feature, so it contains no runtime; name a package with {PACKAGE}, or compile tessera with its default features"
        )));
    }
    if backend == Backend::Llvm {
        return Err(backend.unavailable(format!(
            "this tessera does not contain {LLVM_HELPER}; name a package that has it with {PACKAGE}, or use --backend cranelift"
        )));
    }
    let name = match linker {
        LinkerChoice::Auto | LinkerChoice::Builtin => return Ok(LinkerChoice::Builtin),
        LinkerChoice::Mold => "mold",
        LinkerChoice::System => "system",
    };
    Err(backend.unavailable(format!(
        "--linker {name} needs the objects of a package, which this tessera does not contain; leave --linker out, or name a package with {PACKAGE}"
    )))
}

/// The requirement that this runtime meets. Both come from one source tree.
pub(super) fn requirement() -> runtime_package::Requirement {
    runtime_package::Requirement {
        identity: runtime_package::Identity {
            target: TARGET.into(),
            features: RUNTIME_FEATURES.iter().map(|&name| name.into()).collect(),
            abi: ABI.into(),
            toolchain: concat!("tessera-build:", env!("TESSERA_BUILD_ID"), ";contained").into(),
        },
        components: BTreeSet::from([CORE.into(), LAUNCHER_COMPONENT.into()]),
        available_system_requirements: BTreeSet::from([SYSV.into()]),
        tools: Default::default(),
    }
}

/// The image of a launcher, if it is still what the compiler was given.
pub(super) fn image(component: &str) -> Result<&'static [u8], String> {
    let image = IMAGES.iter().find(|image| image.component == component);
    let image = image.ok_or_else(|| format!("this tessera does not contain {component}"))?;
    intact(image)?;
    Ok(image.data)
}

fn intact(image: &Image) -> Result<(), String> {
    use sha2::{Digest, Sha256};
    if format!("{:x}", Sha256::digest(image.data)) == image.sha256 {
        return Ok(());
    }
    Err(format!(
        "{} in this tessera is damaged: its SHA-256 differs from the one compiled in; install tessera again",
        image.component
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contained_images_are_whole_and_fit_every_launcher() {
        for image in IMAGES {
            intact(image).unwrap();
            native_link::check_image(image.data).unwrap();
        }
        if cfg!(feature = "native-images") {
            for component in [LAUNCHER_COMPONENT, PROVIDER_COMPONENT, NETWORK_COMPONENT] {
                image(component).unwrap();
            }
        }
        let missing = image("native-other-v1").unwrap_err();
        assert_eq!(missing, "this tessera does not contain native-other-v1");
        let damaged = Image {
            component: LAUNCHER_COMPONENT,
            data: b"other",
            sha256: "0",
        };
        assert!(intact(&damaged).unwrap_err().contains("is damaged"));
    }
}
