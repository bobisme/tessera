use super::{CHECKER, cache::file_hash};
use std::{env, fs, io, path::Path, process::Command};

fn add(hash: &mut blake3::Hasher, bytes: &[u8]) {
    hash.update(&(bytes.len() as u64).to_le_bytes());
    hash.update(bytes);
}

pub(super) fn identify(bin: &Path) -> io::Result<String> {
    let probe = |flag: &str| -> io::Result<String> {
        let output = Command::new(bin).arg(flag).output()?;
        if !output.status.success() {
            return Err(io::Error::other(format!("Lean {flag} failed")));
        }
        Ok(String::from_utf8(output.stdout)
            .map_err(io::Error::other)?
            .trim()
            .to_owned())
    };
    let version = probe("--version")?;
    if !version.starts_with("Lean (version 4.36.0,") {
        return Err(io::Error::other(format!(
            "requires {CHECKER}; got {version}"
        )));
    }
    let root = fs::canonicalize(probe("--print-prefix")?)?;
    let mut hash = blake3::Hasher::new_derive_key("tessera CI checker v1");
    for part in [
        env!("TESSERA_BUILD_ID").as_bytes(),
        version.as_bytes(),
        root.as_os_str().as_encoded_bytes(),
        bin.as_os_str().as_encoded_bytes(),
        file_hash(bin)?.as_bytes(),
    ] {
        add(&mut hash, part);
    }
    for name in [
        "LD_LIBRARY_PATH",
        "LD_PRELOAD",
        "DYLD_LIBRARY_PATH",
        "DYLD_INSERT_LIBRARIES",
    ] {
        let value = env::var_os(name).unwrap_or_default();
        add(&mut hash, value.as_encoded_bytes());
    }
    let library = root.join("lib/lean");
    library_stamp(&mut hash, &library, &library)?;
    Ok(hash.finalize().to_hex().to_string())
}

// Lean and Std are transitive imports. Stamp the installed compiler inputs
// without reading gigabytes of interfaces on every reuse. CI reports are
// local to an installation; the host, filesystem and loader are trusted.
fn library_stamp(hash: &mut blake3::Hasher, root: &Path, dir: &Path) -> io::Result<()> {
    let mut paths = fs::read_dir(dir)?
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<io::Result<Vec<_>>>()?;
    paths.sort_unstable();
    for path in paths {
        let metadata = fs::symlink_metadata(&path)?;
        if metadata.is_dir() {
            library_stamp(hash, root, &path)?;
            continue;
        }
        let name = path.file_name().unwrap().as_encoded_bytes();
        if ![
            b".olean".as_slice(),
            b".olean.private",
            b".olean.server",
            b".ir",
            b".so",
            b".dylib",
            b".dll",
        ]
        .iter()
        .any(|suffix| name.ends_with(suffix))
        {
            continue;
        }
        let metadata = fs::metadata(&path)?;
        if !metadata.is_file() {
            return Err(io::Error::other("expected a regular Lean toolchain input"));
        }
        add(
            hash,
            path.strip_prefix(root)
                .unwrap()
                .as_os_str()
                .as_encoded_bytes(),
        );
        add(hash, &metadata.len().to_le_bytes());
        add(hash, format!("{:?}", metadata.modified()?).as_bytes());
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            add(hash, &metadata.dev().to_le_bytes());
            add(hash, &metadata.ino().to_le_bytes());
            add(hash, &metadata.ctime().to_le_bytes());
            add(hash, &metadata.ctime_nsec().to_le_bytes());
        }
    }
    Ok(())
}
