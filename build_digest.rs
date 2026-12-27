// The digest of files and folders, for the build scripts of this package and of
// `runtime/evaluator`.
fn include(hash: &mut blake3::Hasher, path: &std::path::Path) {
    let name = path.as_os_str().as_encoded_bytes();
    hash.update(&(name.len() as u64).to_le_bytes());
    hash.update(name);
    if path.is_dir() {
        let mut children: Vec<_> = std::fs::read_dir(path)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect();
        children.sort();
        for child in children {
            include(hash, &child);
        }
    } else {
        let bytes = std::fs::read(path).unwrap();
        hash.update(&(bytes.len() as u64).to_le_bytes());
        hash.update(&bytes);
    }
}

/// Of the source that both packages compile. A native program holds a plan that only an
/// evaluator of the same source can read.
fn state_source() {
    let mut source = blake3::Hasher::new();
    include(&mut source, std::path::Path::new("src"));
    let source = source.finalize().to_hex();
    println!("cargo:rustc-env=TESSERA_SOURCE_ID={source}");
}
