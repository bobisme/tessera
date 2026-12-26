//! wide-measure PROGRAM: sizes and times of the forms of a program (bn-ox7c5).
use std::time::Instant;
use tessera::{modules::Project, wide_trial};
fn main() {
    for path in std::env::args().skip(1) {
        let start = Instant::now();
        let project = if std::path::Path::new(&path).is_dir() { Project::load_package(&path) } else { Project::load(&path) };
        let linked = match project.and_then(|p| p.link()) { Ok(l) => l, Err(e) => { println!("{path}\trefused\t{}", e.lines().next().unwrap_or("")); continue } };
        let link = start.elapsed();
        let start = Instant::now();
        let program = match linked.trial_program() { Ok(p) => p, Err(e) => { println!("{path}\trefused\t{e}"); continue } };
        let plan = start.elapsed();
        let start = Instant::now();
        let encoded = wide_trial::encode(&program);
        let encode = start.elapsed();
        let (bytes, steps) = encoded.map_or((vec![], 0), |(b, s)| (b, s));
        println!("{path}\tsource {}\tsteps {steps}\tplan {}\tlink_us {}\tplan_us {}\tencode_us {}", linked.source.len(), bytes.len(), link.as_micros(), plan.as_micros(), encode.as_micros());
        if let Some(dir) = std::env::var_os("WIDE_OUT") {
            let name = path.trim_end_matches(".tes").replace(['/', '.'], "_");
            std::fs::write(std::path::Path::new(&dir).join(format!("{name}.plan")), bytes).unwrap();
            std::fs::write(std::path::Path::new(&dir).join(format!("{name}.linked")), &linked.source).unwrap();
        }
    }
}
