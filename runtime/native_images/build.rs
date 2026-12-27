//! Make the images. This runs again only if a source of the launchers changed.
#[path = "../native_cpu/build_package.rs"]
mod build_package;
use build_package::launcher_build::{SECOND_RUN, TARGET, launchers};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    env,
    fmt::Write,
    fs,
    path::{Path, PathBuf},
};

fn main() {
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rerun-if-env-changed={SECOND_RUN}");
    let images = if env::var("TARGET").unwrap() == TARGET {
        match build(&out) {
            Ok(images) => images,
            Err(error) => {
                println!("cargo::error=cannot make the native launchers: {error}");
                println!(
                    "cargo::error=they need cc, GNU binutils and network access for the first build; \
                     to leave native builds out, use --no-default-features"
                );
                return;
            }
        }
    } else {
        "pub static IMAGES: &[Image] = &[];\n".to_owned()
    };
    fs::write(out.join("images.rs"), images).unwrap();
}

fn build(out: &Path) -> Result<String, String> {
    let repository = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let repository = fs::canonicalize(repository).map_err(|e| e.to_string())?;
    let runtime = repository.join("runtime/native_cpu");
    let core = runtime.join("package_core_v1.c");
    // Tests keep their launchers there, so a change is compiled once for both.
    // Anything else is made from scratch, in a directory of its own.
    let quick = env::var("PROFILE").is_ok_and(|profile| profile == "debug");
    let directory = if quick {
        repository.join("target/test-launcher")
    } else {
        out.join("launchers")
    };
    let before = sources(&runtime, &directory, quick).unwrap_or_default();
    let known: Vec<_> = before.iter().map(|path| digest(path)).collect();

    let (cc, _) = build_package::compiler("cc")?;
    let stage = tempfile::tempdir_in(out).map_err(|e| format!("stage images: {e}"))?;
    // Another compiler than ours still gives a working `tessera`.
    let said = std::sync::Once::new();
    let larger = |why| {
        said.call_once(|| {
            println!(
                "cargo::warning=native programs of this tessera are about 200 KB larger than they could be, because its compiler prints backtraces in a way that cannot be left out: {why}"
            );
        });
        Ok(())
    };
    build_package::build(
        &runtime,
        &core,
        &cc,
        &directory,
        stage.path(),
        &build_package::Tested {
            quick,
            ..Default::default()
        },
        &larger,
    )?;

    // The compiler lists what it read, so no source can be forgotten here.
    let mut used = sources(&runtime, &directory, quick)?;
    if used == before && before.iter().map(|path| digest(path)).ne(known) {
        return Err("a source changed during the build; build again".into());
    }
    used.insert(core);
    let files = ["Cargo.toml", "Cargo.lock"];
    used.extend(files.map(|name| runtime.join(name)));
    used.insert(runtime.join("typical_programs.txt"));
    let builders = [
        "package",
        "launcher",
        "images",
        "pieces",
        "constants",
        "backtraces",
    ];
    used.extend(builders.map(|name| runtime.join(format!("build_{name}.rs"))));
    let mut listed = String::new();
    for path in &used {
        println!("cargo::rerun-if-changed={}", path.display());
        let name = path.strip_prefix(&repository).unwrap_or(path);
        writeln!(listed, "{} {}", digest(path)?, name.display()).unwrap();
    }
    let list = out.join("sources.txt");
    fs::write(&list, listed).map_err(|e| e.to_string())?;
    println!("cargo::metadata=sources={}", list.display());

    let mut images = String::from("pub static IMAGES: &[Image] = &[\n");
    for launcher in launchers(quick) {
        let data = fs::read(stage.path().join(launcher.image)).map_err(|e| e.to_string())?;
        fs::write(out.join(launcher.image), &data).map_err(|e| e.to_string())?;
        writeln!(
            images,
            "    Image {{ component: {:?}, data: include_bytes!(concat!(env!(\"OUT_DIR\"), \"/{}\")), sha256: \"{:x}\" }},",
            launcher.component,
            launcher.image,
            Sha256::digest(&data)
        )
        .unwrap();
    }
    Ok(images + "];\n")
}

fn digest(path: &Path) -> Result<String, String> {
    let data = fs::read(path).map_err(|e| format!("read {}: {e}", path.display()))?;
    Ok(blake3::hash(&data).to_hex().to_string())
}

/// Every source of the launchers, from what rustc wrote beside each archive.
fn sources(runtime: &Path, built: &Path, quick: bool) -> Result<BTreeSet<PathBuf>, String> {
    let mut found = BTreeSet::new();
    for launcher in launchers(quick) {
        let directory = built.join(launcher.directory);
        let list = directory
            .join(TARGET)
            .join("release/libtessera_native_launcher.d");
        let text = fs::read_to_string(&list).map_err(|e| format!("{}: {e}", list.display()))?;
        // One line: the archive, a colon, and the files. `\ ` is a space.
        let files = text.split_once(": ").map_or("", |(_, files)| files);
        let files = files.trim_end().replace("\\ ", "\0");
        for file in files.split(' ').filter(|file| !file.is_empty()) {
            let path = runtime.join(file.replace('\0', " "));
            let path = fs::canonicalize(&path).map_err(|e| format!("{}: {e}", path.display()))?;
            add(path, &mut found)?;
        }
    }
    Ok(found)
}

/// The evaluator depends on the whole folder of its source, whose digest is in it.
fn add(path: PathBuf, found: &mut BTreeSet<PathBuf>) -> Result<(), String> {
    if !path.is_dir() {
        found.insert(path);
        return Ok(());
    }
    let entries = fs::read_dir(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    for entry in entries {
        add(entry.map_err(|e| e.to_string())?.path(), found)?;
    }
    Ok(())
}
