//! Private synced PostgreSQL fixture, reusable by storage integration tests.
//! Requires `TESSERA_TEST_POSTGRES_BIN` and a private workspace `TMPDIR`.

use std::path::{Path, PathBuf};
use std::process::Command;
use tempfile::TempDir;

pub struct Cluster {
    bin: PathBuf,
    files: TempDir,
    socket: TempDir,
}

impl Cluster {
    pub fn start() -> Self {
        // libpq can fill omitted fields from its environment. In particular a
        // host address or service could override the private Unix socket.
        for key in ["PGHOSTADDR", "PGSERVICE"] {
            assert!(
                std::env::var_os(key).is_none(),
                "unset {key} for private cluster tests"
            );
        }
        let bin = PathBuf::from(
            std::env::var_os("TESSERA_TEST_POSTGRES_BIN")
                .expect("set TESSERA_TEST_POSTGRES_BIN to the PostgreSQL bin directory"),
        );
        assert!(bin.is_absolute());
        let tmp =
            PathBuf::from(std::env::var_os("TMPDIR").expect("set TMPDIR to workspace target/tmp"))
                .canonicalize()
                .unwrap();
        assert!(!tmp.starts_with("/tmp") && tmp.is_absolute());
        let home = PathBuf::from(std::env::var_os("HOME").unwrap())
            .canonicalize()
            .unwrap();
        assert!(!home.starts_with("/tmp") && home.is_absolute());
        let cluster = Self {
            bin,
            files: tempfile::Builder::new()
                .prefix("pg-journal-")
                .tempdir_in(tmp)
                .unwrap(),
            socket: tempfile::Builder::new()
                .prefix(".pgj-")
                .tempdir_in(home)
                .unwrap(),
        };
        run(Command::new(cluster.bin.join("initdb"))
            .arg("-D")
            .arg(cluster.data())
            .args([
                "--auth=trust",
                "--username=tessera_test",
                "--encoding=UTF8",
                "--no-locale",
                "--no-instructions",
            ]));
        cluster.start_server();
        cluster
    }

    pub fn conninfo(&self) -> String {
        let path = self
            .socket_dir()
            .to_str()
            .unwrap()
            .replace('\\', "\\\\")
            .replace('\'', "\\'");
        format!("host='{path}' port=5432 dbname=postgres user=tessera_test")
    }

    pub fn socket_dir(&self) -> &Path {
        self.socket.path()
    }

    pub fn restart_immediate(&self) {
        run(self.control().args(["-m", "immediate", "stop"]));
        self.start_server();
    }

    fn data(&self) -> PathBuf {
        self.files.path().join("data")
    }

    fn control(&self) -> Command {
        let mut command = Command::new(self.bin.join("pg_ctl"));
        command.arg("-D").arg(self.data()).args(["-w", "-t", "30"]);
        command
    }

    fn start_server(&self) {
        let socket = self.socket.path().to_str().unwrap().replace('\'', "'\\''");
        let options = format!(
            "-k '{socket}' -p 5432 -c listen_addresses='' -c unix_socket_permissions=0700 \
             -c fsync=on -c full_page_writes=on -c synchronous_commit=on"
        );
        run(self
            .control()
            .arg("-l")
            .arg(self.files.path().join("postgres.log"))
            .arg("-o")
            .arg(options)
            .arg("start"));
    }
}

impl Drop for Cluster {
    fn drop(&mut self) {
        if !self.data().join("postmaster.pid").exists() {
            return;
        }
        let out = self.control().args(["-m", "immediate", "stop"]).output();
        if !out.as_ref().is_ok_and(|result| result.status.success()) {
            // A still-running server must not have its files removed.
            self.files.disable_cleanup(true);
            self.socket.disable_cleanup(true);
            eprintln!(
                "could not stop private PostgreSQL: {out:?}; data {:?}, socket {:?}",
                self.files.path(),
                self.socket.path()
            );
        }
    }
}

fn run(command: &mut Command) {
    let output = command
        .output()
        .unwrap_or_else(|error| panic!("{command:?}: {error}"));
    assert!(
        output.status.success(),
        "{command:?}: {}\n{}\n{}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}
