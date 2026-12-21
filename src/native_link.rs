//! CPU object linking for compiler integrations, independent of the launcher.
//!
//! Inputs and the compiler distribution are trusted and must remain immutable
//! throughout validation and linking. Publication is atomic and never replaces
//! an existing destination. The emitted-object CPU policy is an attestation by
//! its producer; ELF headers cannot prove which x86 instructions it contains.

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
    fs::{self, File},
    io::Read,
    path::{Path, PathBuf},
    process::Command,
};

pub const TARGET: &str = "x86_64-unknown-linux-gnu";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CpuPolicy {
    /// The caller attests that its emitter and launcher use the x86-64 baseline.
    X86_64Baseline,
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
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkReport {
    pub target: String,
    pub cpu_policy: CpuPolicy,
    pub runtime_components: BTreeSet<String>,
    /// Host capabilities selected by a verified launcher profile.
    pub host_effects: Vec<&'static str>,
    pub elf_interpreter: Option<String>,
    /// Direct DT_NEEDED entries; transitive dependencies are not inspected.
    pub system_libraries: BTreeSet<String>,
}

fn run(program: &Path, args: &[&str]) -> Result<String, String> {
    let output = Command::new(program)
        .args(args)
        .env("LC_ALL", "C")
        .env_remove("LD_PRELOAD")
        .env_remove("LD_LIBRARY_PATH")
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
    /// The object references the C library's `exp` or `hypot` (the functions
    /// bound by the reference `f64` methods), which glibc provides in libm.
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
            symbols.imports_math |= matches!(raw_name, b"exp" | b"hypot");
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

fn inspect(path: &Path, request: &LinkRequest<'_>) -> Result<LinkReport, String> {
    let mut header = [0u8; 64];
    File::open(path)
        .and_then(|mut file| file.read_exact(&mut header))
        .map_err(|e| format!("linked executable has no ELF header: {e}"))?;
    if &header[..4] != b"\x7fELF"
        || header[4..7] != [2, 1, 1]
        || !matches!(u16::from_le_bytes([header[16], header[17]]), 2 | 3)
        || u16::from_le_bytes([header[18], header[19]]) != 62
        || u64::from_le_bytes(header[24..32].try_into().unwrap()) == 0
        || u16::from_le_bytes([header[56], header[57]]) == 0
    {
        return Err("linked executable has incompatible ELF type, entry or target".into());
    }
    let output = Command::new("readelf")
        .args([
            "--wide",
            "--file-header",
            "--program-headers",
            "--dynamic",
            "--",
        ])
        .arg(path)
        .env("LC_ALL", "C")
        .env_remove("LD_PRELOAD")
        .env_remove("LD_LIBRARY_PATH")
        .output()
        .map_err(|e| format!("dependency inspection requires readelf: {e}"))?;
    if !output.status.success() {
        return Err(format!(
            "readelf failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let text = std::str::from_utf8(&output.stdout).map_err(|e| format!("readelf: {e}"))?;
    if !text.contains("Advanced Micro Devices X86-64")
        || !text.contains("2's complement, little endian")
        || !text.contains("ELF64")
    {
        return Err("linked executable has incompatible ELF target".into());
    }
    let mut interpreter = None;
    let mut libraries = BTreeSet::new();
    for line in text.lines().map(str::trim) {
        if [
            "(RPATH)",
            "(RUNPATH)",
            "(AUDIT)",
            "(DEPAUDIT)",
            "(FILTER)",
            "(AUXILIARY)",
        ]
        .iter()
        .any(|tag| line.contains(tag))
        {
            return Err(format!("unsafe ELF dynamic entry: {line}"));
        }
        if let Some(value) = line.strip_prefix("[Requesting program interpreter: ") {
            let value = value.strip_suffix(']').ok_or("invalid ELF interpreter")?;
            if interpreter.replace(value.to_owned()).is_some() {
                return Err("multiple ELF interpreters".into());
            }
        }
        if let Some((_, needed)) = line.split_once("(NEEDED)") {
            let name = needed
                .trim()
                .strip_prefix("Shared library: [")
                .and_then(|value| value.strip_suffix(']'))
                .ok_or("invalid ELF dependency")?;
            let lower = name.to_ascii_lowercase();
            if [
                "libcuda",
                "libcudart",
                "libcublas",
                "libcudnn",
                "libcufft",
                "libcurand",
                "libcusolver",
                "libcusparse",
                "libnv",
            ]
            .iter()
            .any(|prefix| lower.starts_with(prefix))
            {
                return Err(format!("CPU artifact unexpectedly depends on {name}"));
            }
            libraries.insert(name.to_owned());
        }
    }
    Ok(LinkReport {
        target: request.target.into(),
        cpu_policy: request.cpu_policy,
        runtime_components: request.runtime_requirement.components.clone(),
        host_effects: Vec::new(),
        elf_interpreter: interpreter,
        system_libraries: libraries,
    })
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
        return Err(
            "emitter object must define tessera_fn_0 as a strong global function in executable code and must not define main".into(),
        );
    }
    let mut mains = 0;
    for path in request.launcher_objects {
        let definitions = symbols(path)?;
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
    let parent = request
        .destination
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let tmp = tempfile::Builder::new()
        .prefix(".tessera-link-")
        .tempdir_in(parent)
        .map_err(|e| format!("cannot stage executable in {}: {e}", parent.display()))?;
    let binary = tmp.path().join("app");
    // Absolute operands cannot be mistaken for linker-driver flags, even if
    // a caller supplied a relative filename beginning with '-'.
    let absolute = |path: &Path| {
        fs::canonicalize(path).map_err(|e| format!("cannot resolve object {}: {e}", path.display()))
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
    // Link libm only for an emitter that imports `exp` or `hypot`, so others
    // keep their existing direct dependencies.
    let math: &[&str] = if emitter_symbols.imports_math {
        &["-lm"]
    } else {
        &[]
    };
    let output = Command::new(request.cc)
        .args([
            "-Wl,--no-undefined",
            "-Wl,--gc-sections",
            "-Wl,-z,noexecstack",
            "-o",
        ])
        .arg(&binary)
        .arg(emitter)
        .args(launchers)
        .args(&runtime)
        .args(math)
        .env("LC_ALL", "C")
        .env_remove("LD_PRELOAD")
        .env_remove("LD_LIBRARY_PATH")
        .env_remove("LIBRARY_PATH")
        .output()
        .map_err(|e| format!("cannot launch linker {}: {e}", request.cc.display()))?;
    if !output.status.success() {
        return Err(format!(
            "link failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let report = inspect(&binary, request)?;
    File::open(&binary)
        .and_then(|f| f.sync_all())
        .map_err(|e| format!("cannot sync staged executable: {e}"))?;
    fs::hard_link(&binary, request.destination).map_err(|e| {
        format!(
            "cannot install {} without replacing an existing file: {e}",
            request.destination.display()
        )
    })?;
    Ok(report)
}
