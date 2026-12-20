//! Offline specialization. Compare complete, independently compiled functions
//! against the materialized graph before timing. Only the selected code ships.
use super::*;
use std::{fs, process::Command};

impl Program {
    pub fn candidates(&self) -> Result<Vec<(NativePlan, String)>, String> {
        use NativePlan::*;
        let mut choices = Vec::new();
        for plan in [Materialized, Auto, Separate, Fused, Block8, Block32, Wide] {
            let code = self.rust_for(plan)?;
            if !choices.iter().any(|(_, c)| *c == code) {
                choices.push((plan, code));
            }
        }
        Ok(choices)
    }

    pub fn train(batch: &[(&Program, &[i64])]) -> Result<Vec<NativePlan>, String> {
        if batch.iter().any(|(p, _)| p.scalar_inputs()) {
            return Err("training does not support scalar signatures".into());
        }
        if batch.iter().any(|(p, _)| p.real_inputs()) {
            return Err("training requires integer inputs".into());
        }
        if batch.is_empty() {
            return Ok(vec![]);
        }
        let dir = tempfile::tempdir().map_err(|e| e.to_string())?;
        let write = |name: &str, data: &[u8]| {
            fs::write(dir.path().join(name), data).map_err(|e| e.to_string())
        };
        let mut modules = include_str!("trainer.rs").to_string();
        let mut body = String::from("fn main(){\n");
        let mut plans = Vec::new();
        for (i, (p, xs)) in batch.iter().enumerate() {
            let mut variants = vec![];
            let mut names = vec![];
            for (j, (plan, code)) in p.candidates()?.into_iter().enumerate() {
                let name = format!("p{i}_{j}");
                write(&format!("{name}.rs"), code.as_bytes())?;
                writeln!(modules, "mod {name};").unwrap();
                names.push(format!("{name}::kernel"));
                variants.push(plan);
            }
            let bytes: Vec<u8> = xs.iter().flat_map(|v| v.to_le_bytes()).collect();
            write(&format!("{i}.bin"), &bytes)?;
            writeln!(body, "race(\"{i}.bin\",&[{}]);", names.join(",")).unwrap();
            plans.push(variants);
        }
        write("train.rs", format!("{modules}\n{body}}}").as_bytes())?;
        let run = |cmd: &mut Command| {
            let out = cmd
                .current_dir(dir.path())
                .output()
                .map_err(|e| e.to_string())?;
            if !out.status.success() {
                return Err(String::from_utf8_lossy(&out.stderr).into_owned());
            }
            Ok(String::from_utf8_lossy(&out.stdout).into_owned())
        };
        run(Command::new("rustc").args([
            "--edition=2024",
            "-Ctarget-cpu=native",
            "-O",
            "train.rs",
        ]))?;
        let results = run(&mut Command::new(dir.path().join("train")))?;
        let mut lines = results.lines();
        plans
            .iter()
            .map(|variants| {
                lines
                    .next()
                    .and_then(|s| s.parse::<usize>().ok())
                    .and_then(|i| variants.get(i).copied())
                    .ok_or("invalid trainer result".into())
            })
            .collect()
    }
}
