use tessera::modules::machine::{self, Options};

pub const USAGE: &str = "tessera machine inspect PATH [--step NAME] [--initial NAME] [--terminal NAME] [--event-field NAME]";

pub fn run(args: &[String]) -> Result<String, String> {
    if matches!(args, [flag] if flag == "--help") {
        return Ok(format!("usage: {USAGE}"));
    }
    let [command, path, flags @ ..] = args else {
        return Err(format!("usage: {USAGE}"));
    };
    if command != "inspect" || path.starts_with('-') {
        return Err(format!("usage: {USAGE}"));
    }
    let mut options = Options::default();
    let mut seen = std::collections::BTreeSet::new();
    for pair in flags.chunks(2) {
        let [flag, name] = pair else {
            return Err(format!("expected a name after {}", pair[0]));
        };
        if !seen.insert(flag) || !tessera::source::identifier(name) {
            return Err(format!("usage: {USAGE}"));
        }
        match flag.as_str() {
            "--step" => options.step = name,
            "--initial" => options.initial = name,
            "--terminal" => options.terminal = name,
            "--event-field" => options.event_field = Some(name),
            _ => return Err(format!("usage: {USAGE}")),
        }
    }
    serde_json::to_string_pretty(&machine::inspect(path, options)?).map_err(|e| e.to_string())
}
