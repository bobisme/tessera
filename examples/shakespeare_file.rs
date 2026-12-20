//! Directory-provider launcher for the offline Shakespeare program.
use std::{error::Error, fs::File, path::Path};
use tessera::{
    modules::{DirectoryProvider, EffectBindings, EffectGrants, Project},
    random::Key,
};

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let [directory, name, prompt, seed, step] = args.as_slice() else {
        return Err("usage: shakespeare_file DIRECTORY RELATIVE_FILE PROMPT SEED STEP".into());
    };
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/shakespeare.tes");
    let linked = Project::load(source)?.link()?;
    let plan = linked
        .ordered_plan()?
        .ok_or("missing ordered corpus entry")?;
    let arguments =
        serde_json::to_string(&(name, prompt, Key::new(seed.parse()?), step.parse::<i64>()?))?;
    let mut provider = DirectoryProvider::new(File::open(directory)?)?;
    let grants = EffectGrants::default().read(name);
    let mut bindings = EffectBindings::new(&mut provider, &grants, &grants, &grants);
    let (output, _) = plan
        .run_entry(&arguments, false, &mut bindings)
        .map_err(|failure| failure.to_string())?;
    println!("{output}");
    Ok(())
}
