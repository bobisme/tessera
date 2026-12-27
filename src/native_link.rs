//! CPU object linking for compiler integrations, independent of the launcher.
//!
//! Inputs and the compiler distribution are trusted and must remain immutable
//! throughout validation and linking. Publication is atomic and never replaces
//! an existing destination, but it does not wait for the disk: after a power
//! loss the destination can be missing, empty or incomplete. The emitted-object
//! CPU policy is an attestation by its producer; ELF headers cannot prove which
//! x86 instructions it contains.

#[path = "native_link_elf.rs"]
mod executable;
#[path = "native_link_finish.rs"]
mod finish;
pub(crate) use finish::loaded_size;
pub use finish::{OLDEST_GLIBC, check_image, finish as finish_image};
#[path = "native_runtime_package.rs"]
pub mod runtime_package;
#[cfg(all(test, target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
#[path = "native_link_tests.rs"]
mod tests;

use object::{
    LittleEndian, elf,
    read::elf::{FileHeader, SectionHeader, Sym},
};
use std::{
    collections::BTreeSet,
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

pub const TARGET: &str = "x86_64-unknown-linux-gnu";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CpuPolicy {
    /// The caller attests that its emitter and launcher use the x86-64 baseline.
    X86_64Baseline,
}

/// What connects a program to its launcher. No choice falls back to another,
/// except that `Auto` accepts a driver without mold.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LinkerChoice {
    /// mold if the driver can run it, otherwise the driver's own linker.
    Auto,
    /// mold, or an error if the driver cannot run it.
    Mold,
    /// The driver's own linker.
    System,
    /// This compiler, from the package's launcher images, with no driver.
    #[default]
    Builtin,
}

/// The linker that wrote an executable.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Linker {
    Mold,
    System,
    Builtin,
}

impl Linker {
    pub fn name(self) -> &'static str {
        match self {
            Self::Mold => "mold",
            Self::System => "system",
            Self::Builtin => "builtin",
        }
    }
}

pub struct LinkRequest<'a> {
    pub target: &'a str,
    pub cpu_policy: CpuPolicy,
    /// Exactly one generated module object.
    pub emitter_object: &'a Path,
    /// Precompiled launcher objects; no launcher is selected by this module.
    pub launcher_objects: &'a [PathBuf],
    pub runtime_directory: &'a Path,
    pub runtime_requirement: &'a runtime_package::Requirement,
    pub destination: &'a Path,
    /// A trusted host C linker driver, such as `cc`.
    pub cc: &'a Path,
    pub linker: LinkerChoice,
    /// Keep the unwinding tables and all names of the runtime.
    pub symbols: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkReport {
    pub target: String,
    pub cpu_policy: CpuPolicy,
    pub linker: Linker,
    pub runtime_components: BTreeSet<String>,
    /// The runtime component with the program's `main`, if the caller names it.
    pub launcher: &'static str,
    /// Host capabilities selected by a verified launcher profile.
    pub host_effects: Vec<&'static str>,
    /// Whether the program goes on beyond 64 bits, if the caller says so.
    pub large_ints: crate::native_build::LargeInts,
    pub elf_interpreter: Option<String>,
    /// Direct DT_NEEDED entries; transitive dependencies are not inspected.
    pub system_libraries: BTreeSet<String>,
}

fn run(program: &Path, args: &[&str]) -> Result<String, String> {
    let output = driver(program)
        .args(args)
        .output()
        .map_err(|e| format!("cannot execute {}: {e}", program.display()))?;
    if !output.status.success() {
        return Err(format!(
            "{} failed: {}",
            program.display(),
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    String::from_utf8(output.stdout).map_err(|e| format!("{} output: {e}", program.display()))
}

#[derive(Default)]
struct Symbols {
    kernel_entry: bool,
    main: Option<bool>,
    has_generated: bool,
    /// The object references `exp`, `expf` or `hypot` of the C library
    /// (the functions bound by the reference's methods), which are in libm.
    imports_math: bool,
}

fn symbols(path: &Path) -> Result<Symbols, String> {
    let meta = fs::symlink_metadata(path)
        .map_err(|e| format!("object {} missing or unreadable: {e}", path.display()))?;
    if !meta.file_type().is_file() {
        return Err(format!("object {} is not a regular file", path.display()));
    }
    let bytes = fs::read(path)
        .map_err(|e| format!("object {} missing or unreadable: {e}", path.display()))?;
    let invalid = |error: &dyn std::fmt::Display| {
        format!("cannot inspect symbols in {}: {error}", path.display())
    };
    let wrong_target = || {
        format!(
            "object {} is not an x86-64 little-endian ELF relocatable",
            path.display()
        )
    };
    let data = bytes.as_slice();
    let header = elf::FileHeader64::<LittleEndian>::parse(data).map_err(|_| wrong_target())?;
    let endian = header.endian().map_err(|_| wrong_target())?;
    if header.e_type(endian) != elf::ET_REL
        || header.e_machine(endian) != elf::EM_X86_64
        || header.e_version(endian) != u32::from(elf::EV_CURRENT)
    {
        return Err(wrong_target());
    }
    let sections = header.sections(endian, data).map_err(|e| invalid(&e))?;
    if sections
        .iter()
        .filter(|s| s.sh_type(endian) == elf::SHT_SYMTAB)
        .nth(1)
        .is_some()
    {
        return Err(invalid(&"multiple ELF symbol tables"));
    }
    let table = sections
        .symbols(endian, data, elf::SHT_SYMTAB)
        .map_err(|e| invalid(&e))?;
    let mut names = BTreeSet::new();
    let mut symbols = Symbols::default();
    for (index, symbol) in table.enumerate() {
        // Match externally defined names, including hidden, weak, absolute
        // and common symbols. In particular, weak/common reserved names must
        // not slip past the prohibition just because they cannot be entries.
        if symbol.is_undefined(endian) && !symbol.is_local() {
            let raw_name = table.symbol_name(endian, symbol).map_err(|e| invalid(&e))?;
            symbols.imports_math |= finish::MATH_IMPORTS.contains(&raw_name);
            continue;
        }
        if symbol.is_local() {
            continue;
        }
        let raw_name = table.symbol_name(endian, symbol).map_err(|e| invalid(&e))?;
        let name = std::str::from_utf8(raw_name).map_err(|e| invalid(&e))?;
        if name.is_empty() {
            return Err(invalid(&"empty external symbol name"));
        }
        if !names.insert(name) {
            return Err(format!("duplicate symbol {name:?} in {}", path.display()));
        }
        let section = table
            .symbol_section(endian, symbol, index)
            .map_err(|e| invalid(&e))?;
        if symbol.st_shndx(endian) == elf::SHN_XINDEX && section.is_none() {
            return Err(invalid(&"invalid ELF symbol extended index"));
        }
        let section = section
            .map(|index| sections.section(index))
            .transpose()
            .map_err(|e| invalid(&e))?;
        if name == "main" || name == "tessera_fn_0" {
            const CODE_FLAGS: u64 = (elf::SHF_ALLOC | elf::SHF_EXECINSTR) as u64;
            // Visibility does not affect resolution within the final static
            // link. Require a strong function, not an IFUNC, data in .text,
            // or a symbol that merely has a function type tag outside code.
            let function = symbol.st_bind() == elf::STB_GLOBAL
                && symbol.st_type() == elf::STT_FUNC
                && section.is_some_and(|section| {
                    section.sh_type(endian) == elf::SHT_PROGBITS
                        && section.sh_flags(endian) & CODE_FLAGS == CODE_FLAGS
                });
            if name == "main" {
                symbols.main = Some(function);
            } else {
                symbols.kernel_entry = function;
            }
        }
        symbols.has_generated |= generated_symbol(name);
    }
    Ok(symbols)
}

fn generated_symbol(name: &str) -> bool {
    name.strip_prefix("tessera_fn_")
        .is_some_and(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()))
}

/// A linker name on `PATH`, where every C driver looks for it.
pub(crate) fn on_path(name: &str) -> bool {
    std::env::var_os("PATH")
        .is_some_and(|path| std::env::split_paths(&path).any(|dir| dir.join(name).is_file()))
}

/// A driver invocation that sees no loader or linker overrides.
fn driver(cc: &Path) -> Command {
    let mut command = Command::new(cc);
    command
        .env("LC_ALL", "C")
        .env_remove("LD_PRELOAD")
        .env_remove("LD_LIBRARY_PATH")
        .env_remove("LIBRARY_PATH");
    command
}

const USE_MOLD: &str = "-fuse-ld=mold";

/// Why the driver cannot run mold after a link with it failed or did not leave
/// its mark, or `None` if mold does run.
fn mold_problem(cc: &Path, link: &Output) -> Option<String> {
    let probe = driver(cc).args([USE_MOLD, "-Wl,--version"]).output();
    let probe = probe.ok().filter(|probe| probe.status.success());
    let stderr = String::from_utf8_lossy(&link.stderr);
    if let Some(probe) = probe {
        let mut lines = probe.stdout.split(|&byte| byte == b'\n');
        if lines.any(|line| line.starts_with(b"mold ")) {
            return None;
        }
    } else if !link.status.success() && !stderr.trim().is_empty() {
        return Some(stderr.trim().to_owned());
    }
    Some(format!("{} does not run it", cc.display()))
}

/// Run the chosen linker and return the one that wrote `binary`.
///
/// A link with mold is its own availability check, so it needs no process
/// before it. After a failure, mold is asked for its version. If it answers,
/// the failure is a link error and is reported. Only a mold that cannot run at
/// all lets an automatic choice continue with the system linker.
fn run_linker(
    request: &LinkRequest<'_>,
    binary: &Path,
    arguments: &[OsString],
) -> Result<(Linker, Vec<u8>), String> {
    let run = |linker: Linker| {
        let mut command = driver(request.cc);
        if linker == Linker::Mold {
            // These inputs are small: more threads cost more than they save,
            // and a background process would outlive the build.
            command.args([USE_MOLD, "-Wl,--thread-count=1", "-Wl,--no-fork"]);
        }
        command
            .args(arguments)
            .output()
            .map_err(|e| format!("cannot launch linker {}: {e}", request.cc.display()))
    };
    let read = || {
        fs::read(binary).map_err(|e| format!("the linker reported success but wrote nothing: {e}"))
    };
    let failed = |linker: Linker, output: &Output| {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let mut message = format!("link failed ({} linker", linker.name());
        // A crash leaves no message of its own.
        if stderr.trim().is_empty() {
            message += &format!(", {}", output.status);
        }
        format!("{message}): {}", stderr.trim())
    };
    let mold = match request.linker {
        LinkerChoice::Auto => on_path("ld.mold"),
        LinkerChoice::Mold => true,
        LinkerChoice::System => false,
        LinkerChoice::Builtin => {
            return Err(
                "the builtin linker joins one program to a packaged launcher image; \
                 other objects need cc, with the system linker or mold"
                    .into(),
            );
        }
    };
    if mold {
        let output = run(Linker::Mold)?;
        let written = output.status.success().then(read).transpose();
        if let Ok(Some(data)) = &written
            && executable::linked_by_mold(data)
        {
            return Ok((Linker::Mold, written?.unwrap_or_default()));
        }
        let Some(problem) = mold_problem(request.cc, &output) else {
            return match written? {
                Some(data) => Ok((Linker::Mold, data)),
                None => Err(failed(Linker::Mold, &output)),
            };
        };
        if request.linker == LinkerChoice::Mold {
            return Err(format!("the mold linker is unavailable: {problem}"));
        }
        if let Err(error) = fs::remove_file(binary)
            && error.kind() != std::io::ErrorKind::NotFound
        {
            return Err(format!("cannot discard an incomplete link: {error}"));
        }
    }
    let output = run(Linker::System)?;
    if !output.status.success() {
        return Err(failed(Linker::System, &output));
    }
    Ok((Linker::System, read()?))
}

/// A program to finish without a C driver.
pub struct FinishRequest<'a> {
    pub image: &'a [u8],
    pub emitter_object: &'a Path,
    pub metadata_object: &'a Path,
    pub runtime_requirement: &'a runtime_package::Requirement,
    pub destination: &'a Path,
    /// Keep the unwinding tables and all names of the runtime.
    pub symbols: bool,
}

/// Connect one program to a verified launcher image. On success the new
/// executable is atomically installed without clobbering.
pub fn finish(request: &FinishRequest<'_>) -> Result<LinkReport, String> {
    use std::io::Write;
    let emitter = symbols(request.emitter_object)?;
    if !emitter.kernel_entry || emitter.main.is_some() {
        return Err(KERNEL_RULE.into());
    }
    let read = |path: &Path| fs::read(path).map_err(|e| format!("read {}: {e}", path.display()));
    let (kernel, metadata) = (
        read(request.emitter_object)?,
        read(request.metadata_object)?,
    );
    let data = finish::finish(request.image, &[&kernel, &metadata], request.symbols)?;
    let found = executable::inspect(&data)?;
    let parent = staging_parent(request.destination);
    let mut staged = tempfile::Builder::new();
    staged.prefix(".tessera-link-");
    // A call of its own for the browser build of the website.
    crate::os::executable(&mut staged);
    let mut staged = staged
        .tempfile_in(parent)
        .map_err(|e| format!("cannot stage executable in {}: {e}", parent.display()))?;
    staged
        .write_all(&data)
        .map_err(|e| format!("cannot write executable: {e}"))?;
    // As in `link`, the complete file appears at once and is not flushed.
    let installed = staged.persist_noclobber(request.destination);
    installed.map_err(|e| install_error(request.destination, &e.error))?;
    Ok(LinkReport {
        target: TARGET.into(),
        cpu_policy: CpuPolicy::X86_64Baseline,
        linker: Linker::Builtin,
        runtime_components: request.runtime_requirement.components.clone(),
        launcher: "",
        host_effects: Vec::new(),
        large_ints: Default::default(),
        elf_interpreter: found.interpreter,
        system_libraries: found.libraries,
    })
}

const KERNEL_RULE: &str = "emitter object must define tessera_fn_0 as a strong global function in executable code and must not define main";

fn staging_parent(destination: &Path) -> &Path {
    destination
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
}

fn install_error(destination: &Path, error: &std::io::Error) -> String {
    format!(
        "cannot install {} without replacing an existing file: {error}",
        destination.display()
    )
}

/// The object without its unwinding tables: the headers of those sections, and of
/// their relocations, become empty ones. (mold keeps the tables of sections that are
/// only marked as excluded.)
fn without_tables(mut data: Vec<u8>) -> Result<Vec<u8>, String> {
    use object::{LittleEndian as LE, elf, read::elf::FileHeader};
    let bad = |e: object::Error| format!("invalid object: {e}");
    let mut places = Vec::new();
    let header = elf::FileHeader64::<LE>::parse(&*data).map_err(bad)?;
    let sections = header.sections(LE, &*data).map_err(bad)?;
    for (index, section) in sections.iter().enumerate() {
        let name = sections.section_name(LE, section).map_err(bad)?;
        let name = name.strip_prefix(b".rela").unwrap_or(name);
        if name.starts_with(b".eh_frame") {
            let at = header.e_shoff.get(LE) as usize + index * size_of_val(section);
            places.push(at..at + size_of_val(section));
        }
    }
    for place in places {
        data[place].fill(0);
    }
    Ok(data)
}

/// Link one emitter object, caller-selected launchers and validated runtime.
/// On success the new executable is atomically installed without clobbering.
pub fn link(request: &LinkRequest<'_>) -> Result<LinkReport, String> {
    if !cfg!(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_env = "gnu"
    )) || request.target != TARGET
        || request.runtime_requirement.identity.target != TARGET
    {
        return Err(format!("unsupported native target {:?}", request.target));
    }
    if request.launcher_objects.is_empty() || request.runtime_requirement.components.is_empty() {
        return Err("at least one launcher and runtime component are required".into());
    }
    let triple = run(request.cc, &["-dumpmachine"])?;
    if !matches!(
        triple.trim(),
        "x86_64-linux-gnu" | "x86_64-unknown-linux-gnu" | "x86_64-pc-linux-gnu"
    ) {
        return Err(format!(
            "linker driver has incompatible target {:?}",
            triple.trim()
        ));
    }
    let runtime = runtime_package::verified_components(
        request.runtime_directory,
        request.runtime_requirement,
    )?;
    let emitter_symbols = symbols(request.emitter_object)?;
    if !emitter_symbols.kernel_entry || emitter_symbols.main.is_some() {
        return Err(KERNEL_RULE.into());
    }
    let mut mains = 0;
    // The launcher with the evaluator calls libm itself.
    let mut imports_math = emitter_symbols.imports_math;
    for path in request.launcher_objects {
        let definitions = symbols(path)?;
        imports_math |= definitions.imports_math;
        if definitions.has_generated {
            return Err(format!(
                "launcher {} defines a generated function",
                path.display()
            ));
        }
        if let Some(function) = definitions.main {
            if !function {
                return Err(format!(
                    "launcher {} must define main as a strong global function in executable code",
                    path.display()
                ));
            }
            mains += 1;
        }
    }
    for path in &runtime {
        let definitions = symbols(path)?;
        if definitions.main.is_some() || definitions.has_generated {
            return Err(format!(
                "runtime {} defines a reserved entry symbol",
                path.display()
            ));
        }
    }
    if mains != 1 {
        return Err(format!(
            "launcher objects must define exactly one main, found {mains}"
        ));
    }
    let parent = staging_parent(request.destination);
    let tmp = tempfile::Builder::new()
        .prefix(".tessera-link-")
        .tempdir_in(parent)
        .map_err(|e| format!("cannot stage executable in {}: {e}", parent.display()))?;
    let binary = tmp.path().join("app");
    // Absolute operands cannot be mistaken for linker-driver flags, even if
    // a caller supplied a relative filename beginning with '-'.
    let copies = std::cell::Cell::new(0);
    let absolute = |path: &Path| {
        if request.symbols {
            return fs::canonicalize(path)
                .map_err(|e| format!("cannot resolve object {}: {e}", path.display()));
        }
        let data = fs::read(path).map_err(|e| format!("read {}: {e}", path.display()))?;
        // A linker names the object in its messages, so the copy keeps the name.
        let name = path.file_name().ok_or("an object has no file name")?;
        let folder = tmp
            .path()
            .join(copies.replace(copies.get() + 1).to_string());
        let copy = folder.join(name);
        let staged = |e: std::io::Error| format!("stage object {}: {e}", path.display());
        fs::create_dir(&folder).map_err(staged)?;
        fs::write(&copy, without_tables(data)?).map_err(staged)?;
        fs::canonicalize(&copy).map_err(staged)
    };
    let emitter = absolute(request.emitter_object)?;
    let launchers = request
        .launcher_objects
        .iter()
        .map(|path| absolute(path))
        .collect::<Result<Vec<_>, _>>()?;
    let runtime = runtime
        .iter()
        .map(|path| absolute(path))
        .collect::<Result<Vec<_>, _>>()?;
    // Link libm only for a program that imports one of its functions, so others
    // keep their existing direct dependencies.
    let math: &[&str] = if imports_math { &["-lm"] } else { &[] };
    let mut arguments: Vec<OsString> = [
        "-Wl,--no-undefined",
        "-Wl,--gc-sections",
        "-Wl,-z,noexecstack",
        "-o",
    ]
    .map(OsString::from)
    .into();
    arguments.push(binary.clone().into());
    if !request.symbols {
        // The names of local functions go. What is left of the unwinding tables
        // is that of the C startup files, which needs no index.
        arguments.extend(["-Wl,--discard-all", "-Wl,--no-eh-frame-hdr"].map(OsString::from));
    }
    arguments.push(emitter.into());
    arguments.extend(launchers.into_iter().chain(runtime).map(OsString::from));
    arguments.extend(math.iter().map(OsString::from));
    let (linker, data) = run_linker(request, &binary, &arguments)?;
    let found = executable::inspect(&data)?;
    // The link makes a complete file appear at once, even if this process is
    // killed. It is not flushed to disk: a build can be repeated, and a flush
    // takes as long as the disk is busy.
    fs::hard_link(&binary, request.destination)
        .map_err(|e| install_error(request.destination, &e))?;
    Ok(LinkReport {
        target: request.target.into(),
        cpu_policy: request.cpu_policy,
        linker,
        runtime_components: request.runtime_requirement.components.clone(),
        launcher: "",
        host_effects: Vec::new(),
        large_ints: Default::default(),
        elf_interpreter: found.interpreter,
        system_libraries: found.libraries,
    })
}
