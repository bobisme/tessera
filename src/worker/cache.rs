//! The compiler reconstructs each statement. Only authenticated module
//! bytes from this exact environment may enter a private import directory.
use super::{Claim, Evidence, allowed_axioms, example, theorem};
use serde_json::{Value, json};
use std::{
    env, fs,
    io::{self, Write},
    path::{Path, PathBuf},
    process::Command,
};

const FORMAT: &str = "tessera-local-lean-v1";
const CHECKER: &str = "Lean 4.36.0";

#[test]
fn receipts_bind_the_statement_environment_and_dependencies() {
    let dir = tempfile::tempdir().unwrap();
    let mut cache = Cache {
        dir: dir.path().into(),
        key: local_key(dir.path()).unwrap(),
        environment: "compiler A".into(),
        version: CHECKER.into(),
    };
    assert_eq!(cache.key, local_key(dir.path()).unwrap());
    let claim = Claim::SharedFrequency;
    let input = dir.path().join("test.olean");
    fs::write(&input, b"compiled module").unwrap();
    cache.publish_module(&input).unwrap();
    assert_eq!(cache.module().unwrap(), b"compiled module");
    let mut bytes = fs::read(cache.module_path()).unwrap();
    bytes[32] ^= 1;
    fs::write(cache.module_path(), bytes).unwrap();
    assert!(cache.module().is_none());
    let mut e = Evidence {
        checker: CHECKER.into(),
        rule: theorem(claim),
        axioms: vec!["propext".into()],
    };
    cache.save(claim, &e).unwrap();
    let file = |c: &Cache, k| c.dir.join(format!("{}.json", c.id(k)));
    assert_eq!(cache.load(claim).unwrap().axioms, e.axioms);
    let original = file(&cache, claim);
    let other = Claim::FrequencyContract {
        descending: true,
        most: true,
    };
    fs::copy(&original, file(&cache, other)).unwrap();
    assert!(cache.load(other).is_none());
    cache.environment.push('B');
    fs::copy(&original, file(&cache, claim)).unwrap();
    assert!(cache.load(claim).is_none());
    cache.environment.pop();
    cache.key[0] ^= 1;
    assert!(cache.load(claim).is_none());
    cache.key[0] ^= 1;
    e.axioms.push("sorryAx".into());
    assert!(cache.save(claim, &e).is_err());
    let bad = cache.payload(claim, &e.axioms);
    fs::write(
        &original,
        json!({"receipt":bad,"tag":cache.tag(&bad).to_hex().to_string()}).to_string(),
    )
    .unwrap();
    assert!(cache.load(claim).is_none());
}
const LIMIT: u64 = 128 * 1024;

pub(super) struct Cache {
    dir: PathBuf,
    key: [u8; 32],
    environment: String,
    version: String,
}

fn digest(parts: &[&[u8]]) -> String {
    let mut hash = blake3::Hasher::new();
    for part in parts {
        hash.update(&(part.len() as u64).to_le_bytes());
        hash.update(part);
    }
    hash.finalize().to_hex().to_string()
}

fn file_hash(path: &Path) -> io::Result<blake3::Hash> {
    let mut hash = blake3::Hasher::new();
    io::copy(&mut fs::File::open(path)?, &mut hash)?;
    Ok(hash.finalize())
}

pub(super) fn directory() -> Option<PathBuf> {
    if let Some(path) = env::var_os("TESSERA_CACHE_DIR") {
        return (path != "off").then(|| PathBuf::from(path));
    }
    let base = env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".cache")))?;
    Some(base.join("tessera/proofs-v1"))
}

#[cfg(unix)]
fn private(dir: &Path) -> io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt};
    if !dir.is_absolute() {
        return Err(io::Error::other("expected absolute proof cache path"));
    }
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)?;
    let meta = dir.symlink_metadata()?;
    if !meta.is_dir()
        || meta.uid() != rustix::process::geteuid().as_raw()
        || meta.mode() & 0o077 != 0
    {
        return Err(io::Error::other(
            "proof cache must be a private user-owned directory",
        ));
    }
    Ok(())
}

#[cfg(not(unix))]
fn private(_: &Path) -> io::Result<()> {
    Err(io::Error::other(
        "private proof cache needs Unix permissions",
    ))
}

fn local_key(dir: &Path) -> io::Result<[u8; 32]> {
    let path = dir.join("local.key");
    if !path.try_exists()? {
        let mut bytes = [0; 32];
        getrandom::fill(&mut bytes).map_err(io::Error::other)?;
        let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
        tmp.write_all(&bytes)?;
        // Concurrent first runs must all use the winning key.
        if let Err(e) = tmp.persist_noclobber(&path)
            && e.error.kind() != io::ErrorKind::AlreadyExists
        {
            return Err(e.error);
        }
    }
    let meta = path.symlink_metadata()?;
    if !meta.is_file() || meta.len() != 32 {
        return Err(io::Error::other("invalid proof cache key"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.mode() & 0o077 != 0 || meta.uid() != rustix::process::geteuid().as_raw() {
            return Err(io::Error::other("proof cache key is not private"));
        }
    }
    fs::read(path)?
        .try_into()
        .map_err(|_| io::Error::other("invalid proof cache key length"))
}

impl Cache {
    #[cfg(unix)]
    pub(super) fn endpoint(&self) -> PathBuf {
        let id = self.authenticate("socket", b"").to_hex();
        self.dir.join(format!("worker-{}.sock", &id[..24]))
    }
    pub(super) fn authenticate(&self, domain: &str, data: &[u8]) -> blake3::Hash {
        let mut mac = blake3::Hasher::new_keyed(&self.key);
        mac.update(self.environment.as_bytes())
            .update(domain.as_bytes())
            .update(data)
            .finalize()
    }

    fn module_path(&self) -> PathBuf {
        self.dir.join(format!("{}.module", self.environment))
    }

    // Authenticate the exact bytes copied to the private import directory.
    // A directory containing cached files is never added to LEAN_PATH.
    pub(super) fn module(&self) -> Option<Vec<u8>> {
        let path = self.module_path();
        let meta = path.symlink_metadata().ok()?;
        if !meta.is_file() || meta.len() > 16 * 1024 * 1024 {
            return None;
        }
        let bytes = fs::read(path).ok()?;
        let (tag, data) = bytes.split_at_checked(32)?;
        let tag = blake3::Hash::from_bytes(tag.try_into().ok()?);
        (self.authenticate("module", data) == tag).then(|| data.to_vec())
    }

    pub(super) fn publish_module(&self, path: &Path) -> io::Result<()> {
        let bytes = fs::read(path)?;
        let mut tmp = tempfile::NamedTempFile::new_in(&self.dir)?;
        tmp.write_all(self.authenticate("module", &bytes).as_bytes())?;
        tmp.write_all(&bytes)?;
        tmp.persist(self.module_path())?;
        Ok(())
    }

    pub(super) fn open(dir: PathBuf, bin: &Path) -> io::Result<Self> {
        let probe = |flag: &str| -> io::Result<String> {
            let output = Command::new(bin).arg(flag).output()?;
            if !output.status.success() {
                return Err(io::Error::other("Lean identification failed"));
            }
            Ok(String::from_utf8(output.stdout)
                .map_err(io::Error::other)?
                .trim()
                .to_owned())
        };
        let version = probe("--version")?;
        if !version.starts_with("Lean (version 4.36.0,") {
            return Err(io::Error::other("persistent proofs require Lean 4.36.0"));
        }
        let root = probe("--print-prefix")?;
        let environment = digest(&[
            FORMAT.as_bytes(),
            version.as_bytes(),
            root.as_bytes(),
            bin.as_os_str().as_encoded_bytes(),
            file_hash(bin)?.as_bytes(),
            file_hash(&env::current_exe()?)?.as_bytes(),
            include_bytes!("../../verification/StableTop.lean"),
            include_bytes!("../../verification/Worker.lean"),
        ]);
        private(&dir)?;
        let key = local_key(&dir)?;
        Ok(Self {
            dir,
            key,
            environment,
            version,
        })
    }

    pub(super) fn id(&self, claim: Claim) -> String {
        digest(&[
            self.environment.as_bytes(),
            theorem(claim).as_bytes(),
            example(claim).as_bytes(),
        ])
    }

    fn payload(&self, claim: Claim, axioms: &[String]) -> Value {
        json!({"format":FORMAT,"environment":self.environment,"lean":self.version,
            "id":self.id(claim),"rule":theorem(claim),"statement":example(claim),"axioms":axioms})
    }

    fn tag(&self, payload: &Value) -> blake3::Hash {
        blake3::keyed_hash(&self.key, payload.to_string().as_bytes())
    }

    pub(super) fn load(&self, claim: Claim) -> Option<Evidence> {
        let path = self.dir.join(format!("{}.json", self.id(claim)));
        let meta = path.symlink_metadata().ok()?;
        if !meta.is_file() || meta.len() > LIMIT {
            return None;
        }
        let doc: Value = serde_json::from_slice(&fs::read(path).ok()?).ok()?;
        let payload = &doc["receipt"];
        let tag = blake3::Hash::from_hex(doc["tag"].as_str()?).ok()?;
        if tag != self.tag(payload) {
            return None;
        }
        let axioms: Vec<String> = serde_json::from_value(payload["axioms"].clone()).ok()?;
        if !allowed_axioms(&axioms) || payload != &self.payload(claim, &axioms) {
            return None;
        }
        Some(Evidence {
            checker: CHECKER.into(),
            rule: theorem(claim),
            axioms,
        })
    }

    pub(super) fn save(&self, claim: Claim, evidence: &Evidence) -> io::Result<()> {
        if evidence.checker != CHECKER
            || evidence.rule != theorem(claim)
            || !allowed_axioms(&evidence.axioms)
        {
            return Err(io::Error::other("inconsistent Lean evidence"));
        }
        let payload = self.payload(claim, &evidence.axioms);
        let doc = json!({"tag":self.tag(&payload).to_hex().to_string(),"receipt":payload});
        let mut tmp = tempfile::NamedTempFile::new_in(&self.dir)?;
        serde_json::to_writer_pretty(&mut tmp, &doc)?;
        tmp.persist(self.dir.join(format!("{}.json", self.id(claim))))?;
        Ok(())
    }
}
