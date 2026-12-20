//! One local worker per prover environment. Only authenticated compiler
//! requests enter Lean. Clients check verdicts and axiom dependencies.
use super::{
    Worker,
    cache::{self, Cache},
    lean,
};
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use serde_json::Value;
use std::{
    env, fs,
    io::{self, Read, Write},
    os::unix::{
        fs::{FileTypeExt, MetadataExt},
        net::{SocketAddr, UnixListener, UnixStream},
        process::CommandExt,
    },
    path::Path,
    process::{Command, Stdio},
    time::Duration,
};

const TIMEOUT: Duration = Duration::from_secs(30);
const MAX: usize = 4 * 1024 * 1024;

fn send(stream: &mut UnixStream, cache: &Cache, domain: &str, data: &[u8]) -> io::Result<()> {
    if data.len() > MAX {
        return Err(io::Error::other("oversize worker message"));
    }
    stream.set_write_timeout(Some(TIMEOUT))?;
    stream.write_all(&(data.len() as u32).to_be_bytes())?;
    stream.write_all(cache.authenticate(domain, data).as_bytes())?;
    stream.write_all(data)
}

fn receive(stream: &mut UnixStream, cache: &Cache, domain: &str) -> io::Result<Vec<u8>> {
    stream.set_read_timeout(Some(TIMEOUT))?;
    let mut size = [0; 4];
    stream.read_exact(&mut size)?;
    let len = u32::from_be_bytes(size) as usize;
    if len > MAX {
        return Err(io::Error::other("oversize worker message"));
    }
    let mut tag = [0; 32];
    stream.read_exact(&mut tag)?;
    let mut data = vec![0; len];
    stream.read_exact(&mut data)?;
    if cache.authenticate(domain, &data) != blake3::Hash::from_bytes(tag) {
        return Err(io::Error::other("invalid worker message"));
    }
    Ok(data)
}

fn with_socket_address<T>(
    path: &Path,
    operation: impl FnOnce(&SocketAddr) -> io::Result<T>,
) -> io::Result<T> {
    let address = SocketAddr::from_pathname(path);
    #[cfg(target_os = "linux")]
    if address.is_err() {
        use std::os::fd::AsRawFd;

        // Keep the socket in its private cache directory. A short procfs
        // pathname through the open directory fits in sockaddr_un.
        let dir = fs::File::open(path.parent().unwrap())?;
        let alias = Path::new("/proc/self/fd")
            .join(dir.as_raw_fd().to_string())
            .join(path.file_name().unwrap());
        return operation(&SocketAddr::from_pathname(alias)?);
    }
    operation(&address?)
}

fn connect(cache: &Cache) -> io::Result<UnixStream> {
    let path = cache.endpoint();
    with_socket_address(&path, |address| connect_or_launch(&path, address))
}

fn connect_or_launch(path: &Path, address: &SocketAddr) -> io::Result<UnixStream> {
    if let Ok(stream) = UnixStream::connect_addr(address) {
        return Ok(stream);
    }
    // Serialize simultaneous first launches. The child owns the lifetime lock.
    let launch = fs::File::create(path.with_extension("launch"))?;
    launch.lock()?;
    if let Ok(stream) = UnixStream::connect_addr(address) {
        return Ok(stream);
    }
    let mut child = Command::new(env::current_exe()?)
        .arg("__lean-worker")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()?;
    let mut ready = [0];
    let result = child.stdout.take().unwrap().read_exact(&mut ready);
    if result.is_err() || ready != [1] {
        let _ = child.kill();
        let _ = child.wait();
        return Err(io::Error::other("worker startup failed"));
    }
    // Reap during long batch sessions; standalone clients may exit first.
    std::thread::spawn(move || child.wait());
    UnixStream::connect_addr(address)
}

// An authenticated rejection is final. Only transport failures fall back.
pub(super) fn request(cache: &Cache, body: &str) -> io::Result<io::Result<Value>> {
    exchange(connect(cache)?, cache, body)
}

fn exchange(mut stream: UnixStream, cache: &Cache, body: &str) -> io::Result<io::Result<Value>> {
    let mut nonce = [0; 16];
    getrandom::fill(&mut nonce).map_err(io::Error::other)?;
    let data = [nonce.as_slice(), body.as_bytes()].concat();
    send(&mut stream, cache, "request", &data)?;
    let domain = format!("reply:{}", blake3::hash(&data));
    let reply = receive(&mut stream, cache, &domain)?;
    match serde_json::from_slice::<Value>(&reply)? {
        Value::String(error) => Ok(Err(io::Error::other(error))),
        v if v["ok"] == true && v["diagnostics"].is_array() && v["version"] == "4.36.0" => {
            Ok(Ok(v))
        }
        _ => Err(io::Error::other("invalid Lean verdict")),
    }
}

#[test]
#[ignore = "requires Lean 4.36.0"]
fn rejection_is_final_and_declarations_do_not_leak() {
    let tmp = tempfile::tempdir().unwrap();
    let bin = lean();
    let cache = Cache::open(tmp.path().join("cache"), &bin).unwrap();
    let mut worker = Worker::start_with(&bin, Some(&cache)).unwrap();
    for (body, valid) in [
        ("theorem privateTest : True := by trivial", true),
        ("example : True := privateTest", false),
        ("example : False := by sorry", false),
        ("example : True := by trivial", true),
    ] {
        let (client, server) = UnixStream::pair().unwrap();
        std::thread::scope(|scope| {
            let server = scope.spawn(|| handle(server, &cache, &mut worker));
            let verdict = exchange(client, &cache, body).unwrap();
            assert_eq!(verdict.is_ok(), valid, "{verdict:?}");
            server.join().unwrap().unwrap();
        });
    }
}

fn handle(mut stream: UnixStream, cache: &Cache, worker: &mut Worker) -> io::Result<()> {
    let data = receive(&mut stream, cache, "request")?;
    let body = data
        .get(16..)
        .and_then(|s| str::from_utf8(s).ok())
        .ok_or_else(|| io::Error::other("invalid request"))?;
    let verdict = worker
        .elaborate(body)
        .unwrap_or_else(|e| Value::String(e.to_string()));
    let domain = format!("reply:{}", blake3::hash(&data));
    send(&mut stream, cache, &domain, &serde_json::to_vec(&verdict)?)
}

pub fn serve() -> io::Result<()> {
    let bin = lean();
    let cache = Cache::open(
        cache::directory().ok_or_else(|| io::Error::other("no cache"))?,
        &bin,
    )?;
    let path = cache.endpoint();
    let lock = fs::File::create(path.with_extension("lock"))?;
    lock.try_lock().map_err(io::Error::other)?;
    if path
        .symlink_metadata()
        .is_ok_and(|m| m.file_type().is_socket())
    {
        fs::remove_file(&path)?;
    }
    let listener = with_socket_address(&path, UnixListener::bind_addr)?;
    let inode = path.symlink_metadata()?.ino();
    let still_ours = || path.symlink_metadata().is_ok_and(|m| m.ino() == inode);
    io::stdout().write_all(&[1])?;
    io::stdout().flush()?;
    let mut worker = Worker::start_with(&bin, Some(&cache))?;
    let idle = Timespec {
        tv_sec: 60,
        tv_nsec: 0,
    };
    while poll(&mut [PollFd::new(&listener, PollFlags::IN)], Some(&idle))? > 0 {
        let (stream, _) = listener.accept()?;
        let _ = handle(stream, &cache, &mut worker);
        if worker.child.try_wait()?.is_some() || !still_ours() {
            break;
        }
    }
    if still_ours() {
        let _ = fs::remove_file(&path);
    }
    Ok(())
}
