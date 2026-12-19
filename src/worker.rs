use std::io::{self, BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::{env, fs, path::PathBuf};

fn lean() -> PathBuf {
    if let Some(path) = env::var_os("TESSERA_LEAN") {
        return path.into();
    }
    if let Ok(out) = Command::new("mise").args(["where", "lean@4.36.0"]).output()
        && out.status.success()
    {
        return PathBuf::from(String::from_utf8_lossy(&out.stdout).trim()).join("bin/lean");
    }
    "lean".into()
}

pub struct Worker {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    _dir: tempfile::TempDir,
}

impl Worker {
    pub fn start() -> io::Result<Self> {
        let dir = tempfile::tempdir()?;
        fs::write(
            dir.path().join("StableTop.lean"),
            include_str!("../verification/StableTop.lean"),
        )?;
        fs::write(
            dir.path().join("Worker.lean"),
            include_str!("../verification/Worker.lean"),
        )?;
        let bin = lean();
        // Worker.lean calls findSysroot; a plain `lean` on PATH may be a
        // different version or an unconfigured toolchain shim.
        let prefix = Command::new(&bin).arg("--print-prefix").output()?;
        if !prefix.status.success() {
            return Err(io::Error::other(
                String::from_utf8_lossy(&prefix.stderr).into_owned(),
            ));
        }
        let root = String::from_utf8_lossy(&prefix.stdout);
        let command = || {
            let mut cmd = Command::new(&bin);
            cmd.current_dir(dir.path())
                .env("LEAN_PATH", dir.path())
                .env("LEAN_SYSROOT", root.trim());
            cmd
        };
        let build = command()
            .args([
                "-DwarningAsError=true",
                "-o",
                "StableTop.olean",
                "StableTop.lean",
            ])
            .output()?;
        if !build.status.success() {
            return Err(io::Error::other(format!(
                "building StableTop: {}{}",
                String::from_utf8_lossy(&build.stdout),
                String::from_utf8_lossy(&build.stderr)
            )));
        }
        let mut child = command()
            .args(["--run", "Worker.lean"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let mut worker = Self {
            input: child.stdin.take().unwrap(),
            output: BufReader::new(child.stdout.take().unwrap()),
            child,
            _dir: dir,
        };
        let mut ready = String::new();
        worker.output.read_line(&mut ready)?;
        if ready.trim() != "ready" {
            return Err(io::Error::other(format!(
                "worker failed to initialize: {ready}"
            )));
        }
        Ok(worker)
    }

    pub fn check(&mut self, graph: &tessera::Graph) -> io::Result<()> {
        // Only the compiler generates commands; never send the .tes source.
        let plan = graph.plan(true);
        let body = plan
            .strip_prefix("import StableTop\n")
            .ok_or_else(|| io::Error::other("unknown Lean header"))?;
        if !body.contains("\nexample ") {
            return Err(io::Error::other("missing Lean obligations"));
        }
        serde_json::to_writer(&mut self.input, body)?;
        self.input.write_all(b"\n")?;
        self.input.flush()?;
        let mut line = String::new();
        if self.output.read_line(&mut line)? == 0 {
            return Err(io::Error::other("worker stopped without a verdict"));
        }
        let reply: serde_json::Value = serde_json::from_str(&line)?;
        if reply["ok"] != true || !reply["diagnostics"].is_array() {
            return Err(io::Error::other(format!(
                "Lean did not confirm the proof: {reply}"
            )));
        }
        Ok(())
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
