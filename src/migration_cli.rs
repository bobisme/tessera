use std::{fs, io::Write, path::Path};
use tessera::{Safety, modules::migration::Migration, verification::Session};

pub const USAGE: &str = "tessera migrate PATH --to EDITION [--verify PATCH]";

pub fn run(args: &[String]) -> Result<(), String> {
    let (path, edition, saved) = match args {
        [path, to, edition] if to == "--to" => (path, edition, None),
        [path, to, edition, verify, saved] if to == "--to" && verify == "--verify" => {
            (path, edition, Some(saved))
        }
        _ => return Err(format!("usage: {USAGE}")),
    };
    let migration = Migration::prepare(Path::new(path), edition)?;
    if let Some(saved) = saved {
        let patch = fs::read_to_string(saved).map_err(|e| format!("{saved}: {e}"))?;
        migration.verify_patch(&patch)?;
    }

    let mut session = Session::new(crate::worker::LeanBackend::default());
    let mut claims = 0;
    let (patch, report) = migration.validate(|project| {
        let mut failures = Vec::new();
        crate::checking::check_project(
            project,
            false,
            &mut |label, graph, _, source_id, edition, _| {
                let analysis = graph.analyze();
                if analysis.safety == Safety::Impossible || analysis.unresolved != 0 {
                    failures.push(format!("{label}: impossible or unresolved graph"));
                    return;
                }
                let count = graph.obligations().len() + graph.contract_sites().len();
                if count != 0 {
                    match session.check_source_edition(&graph, source_id, edition) {
                        Ok(proofs)
                            if proofs
                                .receipts
                                .iter()
                                .all(|r| r.evidence.checker == "Lean 4.36.0") =>
                        {
                            claims += count;
                        }
                        Ok(_) => failures.push(format!("{label}: migration requires Lean 4.36.0")),
                        Err(e) => {
                            failures.push(format!("{label}: Lean could not confirm proof: {e}"))
                        }
                    }
                }
            },
            |note| eprintln!("{note}"),
        )?;
        if failures.is_empty() {
            Ok(())
        } else {
            Err(failures.join("\n"))
        }
    })?;
    if saved.is_none() {
        std::io::stdout()
            .lock()
            .write_all(patch.as_bytes())
            .map_err(|e| e.to_string())?;
    }
    eprintln!(
        "{} file(s) changed; {} native tests, {} documentation examples passed; {} illustrations skipped; {} applicable proof site(s) checked",
        report.files, report.tests, report.examples, report.illustrations, claims
    );
    Ok(())
}
