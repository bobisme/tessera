use rustix::process::{Pid, Signal, kill_process};
use std::{
    fs::{self, File},
    io::{Read, Seek},
    path::{Path, PathBuf},
    process::{Child, Command, ExitStatus, Stdio},
    thread,
    time::{Duration, Instant},
};
use tempfile::{TempDir, tempfile_in};

const PG_BIN: &str = "/usr/bin";
const PSQL: &str = "/usr/bin/psql";
const STANDBY_NAME: &str = "tessera_standby";
const POLL: Duration = Duration::from_millis(30);
const START_TIMEOUT: Duration = Duration::from_secs(20);
const SQL_TIMEOUT: Duration = Duration::from_secs(15);
const STOP_TIMEOUT: Duration = Duration::from_secs(8);

/// A fresh primary and named synchronous streaming standby. Both DSNs use private
/// Unix sockets and the `postgres` database. The primary defaults to remote_apply.
pub struct PgReplica {
    primary: Server,
    standby: Server,
    pg_bin: PathBuf,
    psql: PathBuf,
    // Drop both servers before removing their data and sockets.
    root: TempDir,
}

impl PgReplica {
    pub fn start() -> Result<Self, String> {
        for key in ["PGHOSTADDR", "PGSERVICE"] {
            if std::env::var_os(key).is_some() {
                return Err(format!(
                    "unset {key} before starting the private socket fixtures"
                ));
            }
        }
        let pg_bin = PathBuf::from(std::env::var_os("TESSERA_PG_BIN").unwrap_or(PG_BIN.into()));
        let psql = PathBuf::from(std::env::var_os("TESSERA_PSQL").unwrap_or(PSQL.into()));
        // `sockaddr_un` has a small fixed length; the maw workspace path is too long.
        let base = std::env::var_os("TESSERA_PG_TMP")
            .or_else(|| std::env::var_os("HOME"))
            .ok_or("set TESSERA_PG_TMP to a short private directory")?;
        let root = tempfile::Builder::new()
            .prefix(".tpg-")
            .tempdir_in(base)
            .map_err(|err| format!("create private PostgreSQL test directory: {err}"))?;
        if !root.path().is_absolute()
            || !root
                .path()
                .as_os_str()
                .as_encoded_bytes()
                .iter()
                .all(|b| b.is_ascii_alphanumeric() || b"/_-.".contains(b))
        {
            return Err(
                "set TESSERA_PG_TMP to a short absolute path without spaces or quoting".into(),
            );
        }
        let primary_data = root.path().join("primary");
        run(
            command(&pg_bin.join("initdb"))
                .arg("-D")
                .arg(&primary_data)
                .args([
                    "--username=postgres",
                    "--auth=trust",
                    "--no-locale",
                    "--encoding=UTF8",
                ]),
            root.path(),
            Duration::from_secs(45),
        )?;
        fs::write(
            primary_data.join("pg_hba.conf"),
            "local all postgres trust\nlocal replication postgres trust\n",
        )
        .map_err(|err| format!("configure local-only pg_hba.conf: {err}"))?;

        let primary = Server::start(
            &pg_bin,
            root.path(),
            "p",
            primary_data,
            &[
                "synchronous_commit=remote_apply",
                "synchronous_standby_names=FIRST 1 (tessera_standby)",
            ],
        )?;
        eventually("primary accepts SQL", START_TIMEOUT, || {
            sql(&psql, root.path(), &primary.dsn, "SELECT 1").map(|value| value == "1")
        })
        .map_err(|err| primary.with_log(err))?;

        let standby_data = root.path().join("standby");
        run(
            command(&pg_bin.join("pg_basebackup"))
                .arg("-D")
                .arg(&standby_data)
                .args([
                    "--write-recovery-conf",
                    "--no-password",
                    "--checkpoint=fast",
                    "--wal-method=fetch",
                ])
                .arg("--dbname")
                .arg(format!("{} application_name={STANDBY_NAME}", primary.dsn)),
            root.path(),
            Duration::from_secs(45),
        )
        .map_err(|err| primary.with_log(err))?;

        let standby = Server::start(&pg_bin, root.path(), "s", standby_data, &[])?;
        let pair = Self {
            primary,
            standby,
            pg_bin,
            psql,
            root,
        };
        eventually("standby accepts SQL in recovery", START_TIMEOUT, || {
            pair.standby_sql("SELECT pg_is_in_recovery()")
                .map(|value| value == "t")
        })
        .map_err(|err| pair.standby.with_log(err))?;
        eventually("standby is streaming synchronously", START_TIMEOUT, || {
            pair.primary_sql(&format!(
                "SELECT EXISTS (
                    SELECT FROM pg_stat_replication
                    WHERE application_name = '{STANDBY_NAME}'
                      AND state = 'streaming' AND sync_state = 'sync'
                      AND replay_lsn IS NOT NULL
                )"
            ))
            .map(|value| value == "t")
        })
        .map_err(|err| pair.standby.with_log(pair.primary.with_log(err)))?;
        Ok(pair)
    }

    pub fn primary_dsn(&self) -> &str {
        &self.primary.dsn
    }

    /// The endpoint is unchanged when the standby is promoted.
    pub fn standby_dsn(&self) -> &str {
        &self.standby.dsn
    }

    /// Execute SQL in a fresh session and return unaligned, tuples-only output.
    pub fn primary_sql(&self, statement: &str) -> Result<String, String> {
        sql(&self.psql, self.root.path(), self.primary_dsn(), statement)
    }

    pub fn standby_sql(&self, statement: &str) -> Result<String, String> {
        sql(&self.psql, self.root.path(), self.standby_dsn(), statement)
    }

    /// Crash the primary via PostgreSQL immediate shutdown (SIGQUIT, no shutdown
    /// checkpoint), then wait until its postmaster has reaped its children.
    pub fn kill_primary(&mut self) -> Result<(), String> {
        self.primary.stop()
    }

    pub fn promote_standby(&self) -> Result<(), String> {
        if self.primary.child.is_some() {
            return Err("stop the primary before promoting the standby".into());
        }
        run(
            command(&self.pg_bin.join("pg_ctl"))
                .args(["promote", "-w", "-t", "15", "-D"])
                .arg(&self.standby.data),
            self.root.path(),
            START_TIMEOUT,
        )
        .map_err(|err| self.standby.with_log(err))?;
        eventually("standby leaves recovery", START_TIMEOUT, || {
            self.standby_sql("SELECT pg_is_in_recovery()")
                .map(|value| value == "f")
        })
        .map_err(|err| self.standby.with_log(err))
    }
}

struct Server {
    child: Option<Child>,
    data: PathBuf,
    log: PathBuf,
    dsn: String,
}

impl Server {
    fn start(
        pg_bin: &Path,
        root: &Path,
        socket_name: &str,
        data: PathBuf,
        settings: &[&str],
    ) -> Result<Self, String> {
        let socket = root.join(socket_name);
        fs::create_dir(&socket)
            .map_err(|err| format!("create socket directory {}: {err}", socket.display()))?;
        let log = root.join(format!("{socket_name}.log"));
        let output = File::create(&log).map_err(|err| format!("open {}: {err}", log.display()))?;
        let mut postgres = command(&pg_bin.join("postgres"));
        postgres
            .arg("-D")
            .arg(&data)
            .args(["-c", "listen_addresses=", "-c", "port=5432"])
            .args(["-c", "unix_socket_permissions=0700", "-c"])
            .arg(format!("unix_socket_directories={}", socket.display()));
        for setting in settings {
            postgres.args(["-c", setting]);
        }
        // Keep the postmaster as an owned child, rather than daemonizing it with pg_ctl.
        let child = postgres
            .stderr(output.try_clone().map_err(|err| err.to_string())?)
            .stdout(output)
            .spawn()
            .map_err(|err| format!("start postgres for {}: {err}", data.display()))?;
        Ok(Self {
            child: Some(child),
            data,
            log,
            dsn: format!(
                "host={} port=5432 dbname=postgres user=postgres connect_timeout=3",
                socket.display()
            ),
        })
    }

    fn with_log(&self, error: String) -> String {
        match fs::read_to_string(&self.log) {
            Ok(log) => format!("{error}\n{}:\n{log}", self.log.display()),
            Err(err) => format!("{error}\nread {}: {err}", self.log.display()),
        }
    }

    fn stop(&mut self) -> Result<(), String> {
        let Some(child) = &mut self.child else {
            return Ok(());
        };
        if child.try_wait().map_err(|err| err.to_string())?.is_some() {
            self.child = None;
            return Ok(());
        }
        let pid = Pid::from_raw(child.id() as i32).expect("positive postmaster PID");
        match kill_process(pid, Signal::QUIT) {
            Ok(()) | Err(rustix::io::Errno::SRCH) => {}
            Err(err) => return Err(format!("signal postmaster {pid}: {err}")),
        }
        wait_for_exit(child, STOP_TIMEOUT)
            .map_err(|err| format!("stop postmaster {pid}: {err}"))?;
        self.child = None;
        Ok(())
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        if let Err(err) = self.stop() {
            eprintln!("{}", self.with_log(err));
            if let Some(child) = &mut self.child {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
    }
}

fn command(program: &Path) -> Command {
    let mut cmd = Command::new(program);
    // Do not inherit libpq environment defaults or user configuration.
    cmd.env_clear().env("LC_ALL", "C").stdin(Stdio::null());
    if let Some(tmpdir) = std::env::var_os("TMPDIR") {
        cmd.env("TMPDIR", tmpdir);
    }
    cmd
}

fn sql(psql: &Path, root: &Path, dsn: &str, statement: &str) -> Result<String, String> {
    run(
        command(psql)
            .env("PGOPTIONS", "-c statement_timeout=10000")
            .args(["-X", "-w", "-A", "-t", "-q", "-v", "ON_ERROR_STOP=1"])
            .args(["--dbname", dsn, "--command", statement]),
        root,
        SQL_TIMEOUT,
    )
}

fn run(cmd: &mut Command, root: &Path, timeout: Duration) -> Result<String, String> {
    // Regular files avoid a subprocess blocking on a full stdout/stderr pipe.
    let capture = || tempfile_in(root).map_err(|err| format!("capture subprocess output: {err}"));
    let mut stdout = capture()?;
    let mut stderr = capture()?;
    let description = format!("{cmd:?}");
    let mut child = cmd
        .stdout(stdout.try_clone().map_err(|err| err.to_string())?)
        .stderr(stderr.try_clone().map_err(|err| err.to_string())?)
        .spawn()
        .map_err(|err| format!("run {description}: {err}"))?;
    let status = wait_for_exit(&mut child, timeout).map_err(|err| {
        let _ = child.kill();
        let _ = child.wait();
        format!("{description}: {err}")
    });
    let read = |file: &mut File| -> Result<String, String> {
        let mut bytes = Vec::new();
        file.rewind()
            .and_then(|()| file.read_to_end(&mut bytes))
            .map_err(|err| format!("read subprocess output: {err}"))?;
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    };
    let stdout = read(&mut stdout)?;
    if let Ok(status) = status
        && status.success()
    {
        return Ok(stdout.trim_end_matches('\n').to_owned());
    }
    let reason = match status {
        Ok(status) => format!("{description} exited with {status}"),
        Err(err) => err,
    };
    let stderr = read(&mut stderr)?;
    Err(format!("{reason}\nstdout:\n{stdout}\nstderr:\n{stderr}"))
}

fn wait_for_exit(child: &mut Child, timeout: Duration) -> Result<ExitStatus, String> {
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(status) = child.try_wait().map_err(|err| err.to_string())? {
            return Ok(status);
        }
        if Instant::now() >= deadline {
            return Err(format!("did not exit within {timeout:?}"));
        }
        thread::sleep(POLL);
    }
}

pub fn eventually(
    description: &str,
    timeout: Duration,
    mut condition: impl FnMut() -> Result<bool, String>,
) -> Result<(), String> {
    let deadline = Instant::now() + timeout;
    loop {
        let problem = match condition() {
            Ok(true) => return Ok(()),
            Ok(false) => "condition was false".into(),
            Err(err) => err,
        };
        if Instant::now() >= deadline {
            return Err(format!(
                "{description}: timed out after {timeout:?}: {problem}"
            ));
        }
        thread::sleep(POLL);
    }
}
