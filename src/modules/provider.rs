//! Explicit host dispatch for the ordered scalar interpreter.
use crate::random::{Key, RandomError, VirtualSeedProvider};
use crate::{ExecutionFailure, FailureClass};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    io::Write,
};

pub use crate::composite::scalars::IoError;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Capability {
    ReadText,
    WriteText,
    Rename,
    Stdout,
    RandomSystem,
}

impl Capability {
    pub const fn name(self) -> &'static str {
        match self {
            Self::ReadText => "fs.read",
            Self::WriteText => "fs.write",
            Self::Rename => "fs.rename",
            Self::Stdout => "io.stdout",
            Self::RandomSystem => "random.system",
        }
    }
}

#[derive(Debug)]
pub enum ProviderError {
    Modeled(IoError),
    Abort(ExecutionFailure),
}

impl From<IoError> for ProviderError {
    fn from(error: IoError) -> Self {
        Self::Modeled(error)
    }
}

/// Trusted implementations advertise which operations they support. Support
/// is independent of the rights with which the launcher binds the provider.
pub trait EffectProvider {
    /// A side-effect-free declaration, stable for the duration of a run.
    fn supports(&self, capability: Capability) -> bool;

    /// Meter an instruction before evaluation, including pure instructions.
    /// Launcher providers leave this unmetered.
    fn before_step(&mut self) -> Result<(), ExecutionFailure> {
        Ok(())
    }

    /// Visit source instructions even when a folded value could replace them.
    /// Use this when charging deterministic fuel in `before_step`.
    fn requires_source_steps(&self) -> bool {
        false
    }

    fn read_text(&mut self, _path: &str) -> Result<String, ProviderError> {
        Err(missing(Capability::ReadText).into())
    }

    fn write_text(&mut self, _path: &str, _text: &str) -> Result<(), ProviderError> {
        Err(missing(Capability::WriteText).into())
    }

    fn rename(&mut self, _source: &str, _destination: &str) -> Result<(), ProviderError> {
        Err(missing(Capability::Rename).into())
    }

    fn print(&mut self, _text: &str) -> Result<(), ProviderError> {
        Err(missing(Capability::Stdout).into())
    }

    /// Return an ordinary numerical seed. The outer error stops execution;
    /// the inner error is the modeled outcome of the request.
    fn system_seed(&mut self) -> Result<Result<u64, RandomError>, ExecutionFailure> {
        Err(missing(Capability::RandomSystem))
    }
}

impl From<ExecutionFailure> for ProviderError {
    fn from(error: ExecutionFailure) -> Self {
        Self::Abort(error)
    }
}

/// One participant's allowlist. File names are exact provider keys; read
/// and write rights are independent. The empty policy denies everything.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct EffectGrants {
    reads: BTreeSet<String>,
    writes: BTreeSet<String>,
    stdout: bool,
    random_system: bool,
}

impl EffectGrants {
    pub fn read(mut self, path: impl Into<String>) -> Self {
        self.reads.insert(path.into());
        self
    }

    pub fn write(mut self, path: impl Into<String>) -> Self {
        self.writes.insert(path.into());
        self
    }

    pub fn stdout(mut self) -> Self {
        self.stdout = true;
        self
    }

    pub fn random_system(mut self) -> Self {
        self.random_system = true;
        self
    }
}

/// Run-scoped provider and independently supplied authority ceilings.
pub struct EffectBindings<'a> {
    provider: &'a mut dyn EffectProvider,
    grants: [&'a EffectGrants; 3],
    restrictions: &'a [EffectGrants],
}

impl<'a> EffectBindings<'a> {
    pub fn new(
        provider: &'a mut dyn EffectProvider,
        operator: &'a EffectGrants,
        package: &'a EffectGrants,
        delegated: &'a EffectGrants,
    ) -> Self {
        Self {
            provider,
            grants: [operator, package, delegated],
            restrictions: &[],
        }
    }

    pub(crate) fn restrict<'run>(
        &'run mut self,
        restrictions: &'run [EffectGrants],
    ) -> EffectBindings<'run> {
        EffectBindings {
            provider: self.provider,
            grants: self.grants,
            restrictions,
        }
    }

    pub(crate) fn preflight(&self, capability: Capability) -> Result<(), ExecutionFailure> {
        if self.provider.supports(capability) {
            Ok(())
        } else {
            Err(missing(capability))
        }
    }

    fn allows(&self, predicate: impl Fn(&EffectGrants) -> bool) -> bool {
        self.grants
            .into_iter()
            .chain(self.restrictions)
            .all(predicate)
    }

    pub(crate) fn before_step(&mut self) -> Result<(), ExecutionFailure> {
        self.provider.before_step()
    }

    pub(crate) fn requires_source_steps(&self) -> bool {
        self.provider.requires_source_steps()
    }

    fn authorize(&self, allows: impl Fn(&EffectGrants) -> bool) -> Result<(), ProviderError> {
        if self.allows(allows) {
            Ok(())
        } else {
            Err(IoError::Denied.into())
        }
    }

    pub(crate) fn read_text(&mut self, path: &str) -> Result<String, ProviderError> {
        self.authorize(|grants| grants.reads.contains(path))?;
        self.provider.read_text(path)
    }

    pub(crate) fn write_text(&mut self, path: &str, text: &str) -> Result<(), ProviderError> {
        self.authorize(|grants| grants.writes.contains(path))?;
        self.provider.write_text(path, text)
    }

    pub(crate) fn rename(&mut self, source: &str, destination: &str) -> Result<(), ProviderError> {
        self.authorize(|grants| {
            grants.writes.contains(source) && grants.writes.contains(destination)
        })?;
        self.provider.rename(source, destination)
    }

    pub(crate) fn print(&mut self, text: &str) -> Result<(), ProviderError> {
        self.authorize(|grants| grants.stdout)?;
        self.provider.print(text)
    }

    /// Check support and authority before requesting a reusable numerical key.
    pub fn system_seed(&mut self) -> Result<Result<Key, RandomError>, ExecutionFailure> {
        self.preflight(Capability::RandomSystem)?;
        if !self.allows(|grants| grants.random_system) {
            return Ok(Err(RandomError::Denied));
        }
        self.provider.system_seed().map(|seed| seed.map(Key::new))
    }
}

/// OS-backed source for ordinary numerical seeds. Entropy failure becomes
/// `RandomError::Unavailable`; there is no alternate source.
pub struct OsSeedProvider;

impl EffectProvider for OsSeedProvider {
    fn supports(&self, capability: Capability) -> bool {
        capability == Capability::RandomSystem
    }

    fn system_seed(&mut self) -> Result<Result<u64, RandomError>, ExecutionFailure> {
        Ok(getrandom::u64().map_err(|_| RandomError::Unavailable))
    }
}

impl EffectProvider for VirtualSeedProvider {
    fn supports(&self, capability: Capability) -> bool {
        capability == Capability::RandomSystem
    }

    fn system_seed(&mut self) -> Result<Result<u64, RandomError>, ExecutionFailure> {
        Ok(self.next_seed())
    }
}

fn missing(capability: Capability) -> ExecutionFailure {
    let mut failure = ExecutionFailure::new(
        FailureClass::MissingProvider,
        capability.name(),
        format!("no provider bound for {}", capability.name()),
    );
    failure.target = Some("provider".into());
    failure
}

/// The launcher explicitly supplies the writer used for language output.
pub struct StreamProvider<W> {
    stdout: Option<W>,
    seeds: Option<OsSeedProvider>,
}

impl<W: Write> StreamProvider<W> {
    pub fn new(stdout: Option<W>) -> Self {
        Self {
            stdout,
            seeds: None,
        }
    }

    pub fn with_os_seeds(mut self) -> Self {
        self.seeds = Some(OsSeedProvider);
        self
    }
}

impl<W: Write> EffectProvider for StreamProvider<W> {
    fn supports(&self, capability: Capability) -> bool {
        match capability {
            Capability::Stdout => self.stdout.is_some(),
            Capability::RandomSystem => self.seeds.is_some(),
            _ => false,
        }
    }

    fn system_seed(&mut self) -> Result<Result<u64, RandomError>, ExecutionFailure> {
        self.seeds
            .as_mut()
            .ok_or_else(|| missing(Capability::RandomSystem))?
            .system_seed()
    }

    fn print(&mut self, text: &str) -> Result<(), ProviderError> {
        let stdout = self
            .stdout
            .as_mut()
            .ok_or_else(|| missing(Capability::Stdout))?;
        writeln!(stdout, "{text}")
            .and_then(|()| stdout.flush())
            .map_err(|_| {
                ExecutionFailure::new(FailureClass::HostAbort, "print", "output stream failed")
                    .into()
            })
    }
}

/// Deterministic in-memory file and stdout implementation. It never
/// interprets a file key as an operating-system path.
#[derive(Default)]
pub struct VirtualProvider {
    files: BTreeMap<String, String>,
    stdout: String,
    seeds: Option<VirtualSeedProvider>,
}

impl VirtualProvider {
    pub fn with_file(mut self, path: impl Into<String>, text: impl Into<String>) -> Self {
        self.files.insert(path.into(), text.into());
        self
    }

    pub fn with_seed_provider(mut self, seeds: VirtualSeedProvider) -> Self {
        self.seeds = Some(seeds);
        self
    }

    pub fn file(&self, path: &str) -> Option<&str> {
        self.files.get(path).map(String::as_str)
    }

    pub fn stdout(&self) -> &str {
        &self.stdout
    }
}

impl EffectProvider for VirtualProvider {
    fn supports(&self, capability: Capability) -> bool {
        match capability {
            Capability::RandomSystem => self.seeds.is_some(),
            Capability::ReadText
            | Capability::WriteText
            | Capability::Rename
            | Capability::Stdout => true,
        }
    }

    fn system_seed(&mut self) -> Result<Result<u64, RandomError>, ExecutionFailure> {
        self.seeds
            .as_mut()
            .ok_or_else(|| missing(Capability::RandomSystem))?
            .system_seed()
    }

    fn read_text(&mut self, path: &str) -> Result<String, ProviderError> {
        self.files
            .get(path)
            .cloned()
            .ok_or(IoError::NotFound.into())
    }

    fn write_text(&mut self, path: &str, text: &str) -> Result<(), ProviderError> {
        self.files.insert(path.into(), text.into());
        Ok(())
    }

    fn rename(&mut self, source: &str, destination: &str) -> Result<(), ProviderError> {
        let text = self.files.remove(source).ok_or(IoError::NotFound)?;
        self.files.insert(destination.into(), text);
        Ok(())
    }

    fn print(&mut self, text: &str) -> Result<(), ProviderError> {
        self.stdout.push_str(text);
        self.stdout.push('\n');
        Ok(())
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum HostOp {
    ReadText,
    WriteText,
    Rename,
    Print,
    TryReadText,
    TryWriteText,
    TryRename,
    TryPrint,
    SystemSeed,
}

impl HostOp {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::ReadText => "readText",
            Self::WriteText => "writeText",
            Self::Rename => "rename",
            Self::Print => "print",
            Self::TryReadText => "tryReadText",
            Self::TryWriteText => "tryWriteText",
            Self::TryRename => "tryRename",
            Self::TryPrint => "tryPrint",
            Self::SystemSeed => "systemSeed",
        }
    }

    pub(crate) fn capability(self) -> Capability {
        match self {
            Self::ReadText | Self::TryReadText => Capability::ReadText,
            Self::WriteText | Self::TryWriteText => Capability::WriteText,
            Self::Rename | Self::TryRename => Capability::Rename,
            Self::Print | Self::TryPrint => Capability::Stdout,
            Self::SystemSeed => Capability::RandomSystem,
        }
    }

    pub(crate) fn returns_result(self) -> bool {
        matches!(
            self,
            Self::TryReadText
                | Self::TryWriteText
                | Self::TryRename
                | Self::TryPrint
                | Self::SystemSeed
        )
    }

    pub(crate) fn effect(self) -> &'static str {
        match self.capability() {
            Capability::Rename => Capability::WriteText.name(),
            capability => capability.name(),
        }
    }

    pub(crate) fn arity(self) -> usize {
        match self {
            Self::SystemSeed => 0,
            Self::WriteText | Self::TryWriteText | Self::Rename | Self::TryRename => 2,
            Self::ReadText | Self::TryReadText | Self::Print | Self::TryPrint => 1,
        }
    }
}
