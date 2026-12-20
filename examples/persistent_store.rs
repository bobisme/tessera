//! Directory-provider launcher for the single-writer Tessera example.
use std::{error::Error, path::Path};
use tessera::modules::{DirectoryProvider, EffectBindings, EffectGrants, Project};

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let (directory, file, command, key, value) = match args.as_slice() {
        [directory, file, command, key] if command == "get" => (directory, file, command, key, ""),
        [directory, file, command, key, value] if command == "put" => {
            (directory, file, command, key, value.as_str())
        }
        _ => return Err("usage: persistent_store DIRECTORY FILE (get KEY | put KEY VALUE)".into()),
    };
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/persistent-store.tes");
    let linked = Project::load(path)?.link()?;
    let plan = linked
        .ordered_plan()?
        .ok_or("missing ordered store entry")?;
    let mut provider =
        DirectoryProvider::open_root(Path::new(directory))?.with_atomic_replacement()?;
    let mut grants = EffectGrants::default().read(file);
    if command == "put" {
        grants = grants.write(file);
    }
    let mut bindings = EffectBindings::new(&mut provider, &grants, &grants, &grants);
    let arguments = serde_json::to_string(&(command, file, key, value))?;
    let (output, _) = plan.run_entry(&arguments, false, &mut bindings)?;
    println!("{output}");
    Ok(())
}
