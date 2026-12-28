//! Build the runtime's objects and images: for a package, which
//! `examples/native-runtime-distribution.rs` writes, and for the `tessera`
//! binary, which contains the images (`runtime/native_images`).
#[path = "build_backtraces.rs"]
pub(crate) mod backtraces;
#[path = "build_images.rs"]
pub(crate) mod image_build;
#[path = "build_launcher.rs"]
pub(crate) mod launcher_build;
use launcher_build::{LAUNCHERS, Launcher};
use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};

pub(crate) const CORE_FILE: &str = "cpu-core-v1.o";
pub(crate) const CORE_FLAGS: &[&str] = &[
    "-std=c11",
    "-O2",
    "-march=x86-64",
    "-fPIC",
    "-ffreestanding",
    "-fno-stack-protector",
    "-Wall",
    "-Wextra",
    "-Werror",
];
pub(crate) const STRIP_FLAGS: &[&str] = &["--strip-debug"];

pub(crate) fn executable(name: &str) -> Result<PathBuf, String> {
    let path = Path::new(name);
    if path.components().count() > 1 {
        return fs::canonicalize(path).map_err(|e| format!("{name}: {e}"));
    }
    for dir in env::split_paths(&env::var_os("PATH").unwrap_or_default()) {
        let candidate = dir.join(name);
        if candidate.is_file() {
            return fs::canonicalize(candidate).map_err(|e| format!("{name}: {e}"));
        }
    }
    Err(format!("{name} not found on PATH"))
}

pub(crate) fn output(program: &Path, args: &[&str]) -> Result<Vec<u8>, String> {
    checked(Command::new(program).args(args))
}

pub(crate) fn checked(command: &mut Command) -> Result<Vec<u8>, String> {
    let program = command.get_program().to_owned();
    let program = Path::new(&program);
    let result = command
        .output()
        .map_err(|e| format!("{}: {e}", program.display()))?;
    if !result.status.success() {
        return Err(format!(
            "{} failed: {}",
            program.display(),
            String::from_utf8_lossy(&result.stderr)
        ));
    }
    let mut bytes = result.stdout;
    bytes.extend_from_slice(&result.stderr);
    Ok(bytes)
}

/// The C compiler, if it is one for the only target.
pub(crate) fn compiler(name: &str) -> Result<(PathBuf, String), String> {
    let cc = executable(name)?;
    let triple = output(&cc, &["-dumpmachine"])?;
    let triple = String::from_utf8(triple).map_err(|e| e.to_string())?;
    if !matches!(
        triple.trim(),
        "x86_64-linux-gnu" | "x86_64-unknown-linux-gnu" | "x86_64-pc-linux-gnu"
    ) {
        return Err(format!(
            "C compiler target {:?} is not x86-64 GNU/Linux",
            triple.trim()
        ));
    }
    Ok((cc, triple))
}

/// What only the package of a test has, or a compiler for work on tessera.
#[derive(Default)]
pub(crate) struct Tested<'a> {
    /// The launchers may come from a compiler cache that Cargo's configuration
    /// names, which saves time in a new folder. It can give code that was compiled
    /// elsewhere, and changes the paths in it. A released launcher is only what the
    /// compiler made of these sources here (bn-wof8u).
    pub(crate) cached: bool,
    /// The component of the launcher in the place of the provider launcher.
    pub(crate) swapped: Option<String>,
    /// The images keep what a program does not need, filled with a pattern.
    pub(crate) filled: bool,
    /// More flags for the compiler of the launchers.
    pub(crate) flags: &'a [&'a str],
}

/// Write the core object, and an object and an image of each launcher, into
/// `stage`. Cargo builds the launchers in `launcher_target`. If the compiler is
/// one whose backtraces cannot be left out, `larger` hears why and decides.
pub(crate) fn build(
    runtime: &Path,
    core: &Path,
    cc: &Path,
    launcher_target: &Path,
    stage: &Path,
    tested: &Tested<'_>,
    larger: &(dyn Fn(String) -> Result<(), String> + Sync),
) -> Result<(), String> {
    let strip = executable("strip")?;
    let object = stage.join(CORE_FILE);
    checked(
        Command::new(cc)
            .args(CORE_FLAGS)
            .arg("-c")
            .arg(core)
            .arg("-o")
            .arg(&object),
    )?;
    let undefined = Command::new("nm")
        .arg("-u")
        .arg(&object)
        .output()
        .map_err(|e| format!("runtime dependency inspection requires nm: {e}"))?;
    if !undefined.status.success() || !undefined.stdout.is_empty() {
        return Err(format!(
            "runtime object has unresolved dependencies or nm failed: {}{}",
            String::from_utf8_lossy(&undefined.stdout),
            String::from_utf8_lossy(&undefined.stderr)
        ));
    }
    let named = |component: &str| {
        let found = LAUNCHERS.iter().find(|it| it.component == component);
        found.unwrap_or_else(|| panic!("no launcher {component}"))
    };
    let provider = named("native-provider-v1");
    let swap = tested.swapped.as_deref().map(named);
    let link = |launcher: &Launcher| {
        let (linked, output) = (stage.join(launcher.object), stage.join(launcher.image));
        let swap = swap.filter(|_| launcher.component == provider.component);
        let launcher = swap.unwrap_or(launcher);
        // Each variant writes the same archive name, so each has its own directory.
        let directory = launcher_target.join(launcher.directory);
        let (mut command, archive) =
            launcher_build::archive(runtime, &directory, launcher.feature, tested.flags);
        if !tested.cached {
            // Empty, not removed: then no configuration counts.
            command.env("RUSTC_WRAPPER", "");
            command.env("RUSTC_WORKSPACE_WRAPPER", "");
            command.args(launcher_build::own_folders(runtime, &directory));
        }
        checked(&mut command)?;
        checked(
            Command::new(cc)
                .arg("-r")
                .args(launcher_build::ROOTS)
                .args(launcher.roots.iter().copied().flatten())
                .arg("-o")
                .arg(&linked)
                .arg(&archive),
        )?;
        checked(Command::new(&strip).args(STRIP_FLAGS).arg(&linked))?;
        let list = |more: &[&str]| {
            let mut nm = Command::new("nm");
            let nm = nm.args(["--no-sort", "--format=posix"]).args(more);
            let listed = checked(nm.arg(&linked))?;
            String::from_utf8(listed).map_err(|e| e.to_string())
        };
        let data = fs::read(&linked).map_err(|e| format!("read the launcher: {e}"))?;
        match backtraces::silence(&data, &list(&[])?, &list(&["--demangle"])?) {
            Ok(data) => {
                fs::write(&linked, data).map_err(|e| format!("write the launcher: {e}"))?;
            }
            Err(why) => larger(why)?,
        }
        let image = image_build::Image {
            launcher: &linked,
            core: &object,
            openings: launcher.openings,
            output: &output,
            filled: tested.filled,
        };
        image_build::link(&image, cc, stage, &checked)
    };
    // Each release build is mostly one thread that optimizes the whole launcher.
    std::thread::scope(|scope| {
        let builds: Vec<_> = LAUNCHERS
            .iter()
            .map(|launcher| scope.spawn(|| link(launcher)))
            .collect();
        builds
            .into_iter()
            .try_for_each(|build| build.join().expect("launcher build"))
    })
}
