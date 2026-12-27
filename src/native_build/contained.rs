//! The runtime inside this binary: an image of each launcher
//! (`runtime/native_images`). It has no objects for other linkers. The helper for
//! LLVM is a file of its own, whose digest is compiled in.
use super::*;
use std::path::PathBuf;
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
    let name = match linker {
        LinkerChoice::Auto | LinkerChoice::Builtin => return Ok(LinkerChoice::Builtin),
        LinkerChoice::Mold => "mold",
        LinkerChoice::System => "system",
    };
    Err(backend.unavailable(format!(
        "--linker {name} needs the objects of a package, which this tessera does not contain; leave --linker out, or name a package with {PACKAGE}"
    )))
}

/// The SHA-256 of the helper and its place below `target/tessera-llvm`, as
/// `sha256sum` writes them. Its directory is the key of what it is made from.
/// `build.py` uses pinned tools only, so everybody's helper has this digest.
const PINNED: &str = include_str!("../../runtime/native_llvm/helper.sha256");

/// Where this `tessera` can have its helper: beside it, in `lib` of an
/// installation, or in the checkout that it was compiled in, which may contain
/// it in a workspace. Never on `PATH` or in the working directory.
fn helper_places(tessera: &Path, place: &str) -> Vec<PathBuf> {
    let Some(folder) = tessera.parent() else {
        return vec![];
    };
    let mut places = vec![folder.join(LLVM_HELPER)];
    places.extend(
        folder
            .parent()
            .map(|root| root.join("lib/tessera").join(place)),
    );
    let checkouts = folder.ancestors();
    places.extend(checkouts.map(|root| root.join("target/tessera-llvm").join(place)));
    places
}

/// The LLVM helper that belongs to this `tessera`.
pub(super) fn helper() -> Result<PathBuf, String> {
    let tessera = std::env::current_exe().and_then(fs::canonicalize);
    let tessera = tessera.map_err(|e| format!("cannot find the file of this tessera: {e}"))?;
    let (sha256, place) = PINNED.trim_end().split_once("  ").expect("a pinned helper");
    let mut other = None;
    for path in helper_places(&tessera, place) {
        if !path.exists() {
            continue;
        }
        match runtime_package::check_program(&path, sha256) {
            Ok(()) => return Ok(path),
            Err(why) => _ = other.get_or_insert((path, why)),
        }
    }
    let found = other.map_or_else(
        || format!("this tessera has no {LLVM_HELPER}, the program that --release and --backend llvm need"),
        |(path, why)| format!("{} is not the {LLVM_HELPER} of this tessera: {why}", path.display()),
    );
    let folder = tessera.parent().unwrap_or(&tessera).display();
    Err(format!(
        "{found}. To get it, run `python3 runtime/native_llvm/build.py` in a checkout of the same version, which downloads 1.2 GB, and copy the file that it names to {folder}. Or build with --backend cranelift, which does not need it"
    ))
}

/// A debug build leaves the evaluator out, because it takes long to make
/// (`second_run` in `runtime/native_cpu/build_launcher.rs`).
pub(super) const NO_SECOND_RUN: &str = "this tessera was built without large Ints for native programs; a release build has them, and so has a debug build with TESSERA_SECOND_RUN=1";

/// The requirement that this runtime meets. Both come from one source tree.
pub(super) fn requirement() -> runtime_package::Requirement {
    runtime_package::Requirement {
        identity: runtime_package::Identity {
            target: TARGET.into(),
            features: (RUNTIME_FEATURES.iter())
                .chain(second_run().then_some(&SECOND_RUN_FEATURE))
                .map(|&name| name.into())
                .collect(),
            abi: ABI.into(),
            toolchain: concat!("tessera-build:", env!("TESSERA_BUILD_ID"), ";contained").into(),
        },
        components: BTreeSet::from([CORE.into(), LAUNCHER_COMPONENT.into()]),
        available_system_requirements: BTreeSet::from([SYSV.into()]),
        tools: Default::default(),
    }
}

/// Whether native programs of this `tessera` can go on beyond 64 bits.
pub(super) fn second_run() -> bool {
    (IMAGES.iter()).any(|image| image.component == SECOND_RUN_COMPONENT)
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
            let all = [
                LAUNCHER_COMPONENT,
                PROVIDER_COMPONENT,
                NETWORK_COMPONENT,
                REGEX_COMPONENT,
            ];
            for component in all {
                // Its name is in the list of functions that programs may call.
                let name = b"nc_regex_spans_v1";
                let mut parts = image(component).unwrap().windows(name.len());
                let has = parts.any(|part| part == name);
                assert_eq!(has, component == REGEX_COMPONENT, "{component}");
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
