//! Reusable synchronous host adapter for a deliberately narrow workflow kernel.
//!
//! This is a Rust host API, not a stable C ABI or a launcher. The trusted host
//! must open the production journal with its expected program/codec identity,
//! and supply an admitted native entry with exactly the signature below.
//! Version 1 supports pure `(Int, Int) -> Int` transitions only. It does not
//! bridge emitted effects, suspend a kernel, dispatch commands, implement a
//! scheduler, or provide simulation fuel accounting for a running kernel.
//! It is not yet registered, distributed or wired into the native CLI. A host
//! must verify the entry's identity, exact signature, and purity before calling.
//! Journal records use little-endian i64 events and versioned i64 heads; do not
//! open an existing application journal under this codec. The caller must pin
//! the kernel, codec and event interpretation in the journal identity.
//! Journal errors, including an ambiguous commit, are returned unchanged: the
//! host must reopen and reconcile them, never blindly retry an external effect.
use tessera::simulation::{self, Timer, World};
#[cfg(any(feature = "durable-sqlite", feature = "durable-postgres"))]
use tessera::{
    journal::{self, Command, Commit, WorkflowJournal},
    observe::Classification,
};

/// An uninhabited service slot when no journal implementation was compiled.
#[cfg(not(any(feature = "durable-sqlite", feature = "durable-postgres")))]
pub enum WorkflowJournal {}

#[cfg(any(feature = "durable-sqlite", feature = "durable-postgres"))]
const HEAD: &[u8] = b"TES_NATIVE_I64_HEAD\x01";
pub const MAJOR: u16 = 1;
pub const MINOR: u16 = 0;
pub const JOURNAL: u64 = 1;
pub const SIMULATION_TIMERS: u64 = 2;
const KNOWN: u64 = JOURNAL | SIMULATION_TIMERS;

/// A validated entry is a synchronous, non-unwinding native SSA function.
pub type EntryV1 = unsafe extern "C" fn(*const u64, *mut u64, *mut u64) -> u32;

#[derive(Clone, Copy)]
pub struct RequestV1 {
    pub major: u16,
    pub minimum_minor: u16,
    pub required: u64,
}

#[derive(Debug)]
pub enum Error {
    Incompatible,
    MissingComponent,
    Withheld,
    InvalidInput,
    InvalidHead,
    Stale {
        actual: i64,
    },
    Kernel {
        status: u32,
        failure: [u64; 3],
    },
    #[cfg(any(feature = "durable-sqlite", feature = "durable-postgres"))]
    Journal(journal::Error),
}

#[cfg(any(feature = "durable-sqlite", feature = "durable-postgres"))]
impl From<journal::Error> for Error {
    fn from(error: journal::Error) -> Self {
        Self::Journal(error)
    }
}

/// Caller-owned service references are never retained beyond this borrow.
pub struct AdapterV1<'a> {
    required: u64,
    #[cfg(any(feature = "durable-sqlite", feature = "durable-postgres"))]
    journal: Option<&'a mut dyn WorkflowJournal>,
    world: Option<&'a mut World>,
}

impl<'a> AdapterV1<'a> {
    pub fn new(
        request: RequestV1,
        #[cfg(any(feature = "durable-sqlite", feature = "durable-postgres"))] journal: Option<
            &'a mut dyn WorkflowJournal,
        >,
        #[cfg(not(any(feature = "durable-sqlite", feature = "durable-postgres")))] journal: Option<
            &'a mut WorkflowJournal,
        >,
        world: Option<&'a mut World>,
    ) -> Result<Self, Error> {
        if request.major != MAJOR || request.minimum_minor > MINOR || request.required & !KNOWN != 0
        {
            return Err(Error::Incompatible);
        }
        if request.required & JOURNAL != 0
            && (!cfg!(any(
                feature = "durable-sqlite",
                feature = "durable-postgres"
            )) || journal.is_none())
            || request.required & SIMULATION_TIMERS != 0 && world.is_none()
        {
            return Err(Error::MissingComponent);
        }
        Ok(Self {
            required: request.required,
            #[cfg(any(feature = "durable-sqlite", feature = "durable-postgres"))]
            journal,
            world,
        })
    }

    /// Snapshot heads and intents through the production journal. Validate
    /// every head before publishing any recovery result.
    #[cfg(any(feature = "durable-sqlite", feature = "durable-postgres"))]
    pub fn recover(&mut self) -> Result<journal::Recovery, Error> {
        if self.required & JOURNAL == 0 {
            return Err(Error::MissingComponent);
        }
        let recovery = self
            .journal
            .as_deref_mut()
            .ok_or(Error::MissingComponent)?
            .recover()?;
        for head in &recovery.workflows {
            decode(&head.state)?;
        }
        Ok(recovery)
    }

    /// Execute one pure transition, then atomically commit its new head and
    /// intents. Already-consumed identical events are not executed again.
    ///
    /// # Safety
    /// `entry` must be a live, verified, synchronous non-unwinding function
    /// accepting two i64 words and returning one i64 word with a three-word
    /// failure lane; it must not retain pointers or perform host effects.
    #[cfg(any(feature = "durable-sqlite", feature = "durable-postgres"))]
    pub unsafe fn apply(
        &mut self,
        entry: EntryV1,
        input: TransitionV1<'_>,
    ) -> Result<Commit, Error> {
        if input.classification != Classification::Public {
            return Err(Error::Withheld);
        }
        if self.required & JOURNAL == 0 {
            return Err(Error::MissingComponent);
        }
        if input.expected_revision < 0
            || !valid_id(input.workflow_id)
            || !valid_id(input.event_id)
            || input.commands.len() > 128
            || input
                .commands
                .iter()
                .any(|command| !valid_id(command.operation_id))
        {
            return Err(Error::InvalidInput);
        }
        let journal = self.journal.as_deref_mut().ok_or(Error::MissingComponent)?;
        let event = input.event.to_le_bytes();
        if let Some(revision) =
            journal.consumed_revision(input.workflow_id, input.event_id, &event)?
        {
            return Ok(Commit::AlreadyApplied { revision });
        }
        let head = journal.state(input.workflow_id)?;
        let (actual, state) = match head {
            Some(head) => (head.revision, decode(&head.state)?),
            None => (0, 0),
        };
        if input.expected_revision != actual {
            return Err(Error::Stale { actual });
        }
        let args = [state as u64, input.event as u64];
        let mut result = [0u64; 1];
        let mut failure = [0u64; 3];
        let status = unsafe { entry(args.as_ptr(), result.as_mut_ptr(), failure.as_mut_ptr()) };
        if status != 0 {
            return Err(Error::Kernel { status, failure });
        }
        let mut state = HEAD.to_vec();
        state.extend_from_slice(&(result[0] as i64).to_le_bytes());
        Ok(journal.commit_classified(
            journal::Transition {
                workflow_id: input.workflow_id,
                expected_revision: actual,
                event_id: input.event_id,
                event: &event,
                state: &state,
                commands: input.commands,
            },
            input.classification,
        )?)
    }

    /// Direct access to the production virtual timer model, not an emitted
    /// kernel simulation or a substitute for scheduler/provider integration.
    pub fn schedule_timer(
        &mut self,
        source: u64,
        delay_ns: i64,
    ) -> Result<simulation::Outcome<Timer>, Error> {
        if self.required & SIMULATION_TIMERS == 0 {
            return Err(Error::MissingComponent);
        }
        Ok(self
            .world
            .as_deref_mut()
            .ok_or(Error::MissingComponent)?
            .schedule_timer(source, delay_ns))
    }

    pub fn advance_timers(&mut self) -> Result<simulation::Outcome<Vec<Timer>>, Error> {
        if self.required & SIMULATION_TIMERS == 0 {
            return Err(Error::MissingComponent);
        }
        Ok(self
            .world
            .as_deref_mut()
            .ok_or(Error::MissingComponent)?
            .advance_to_next_timer())
    }
}

#[cfg(any(feature = "durable-sqlite", feature = "durable-postgres"))]
pub struct TransitionV1<'a> {
    pub workflow_id: &'a str,
    pub expected_revision: i64,
    pub event_id: &'a str,
    pub event: i64,
    pub commands: &'a [Command<'a>],
    /// Includes values and all dependencies controlling presence and order.
    pub classification: Classification,
}

#[cfg(any(feature = "durable-sqlite", feature = "durable-postgres"))]
fn decode(state: &[u8]) -> Result<i64, Error> {
    let bytes = state.strip_prefix(HEAD).ok_or(Error::InvalidHead)?;
    Ok(i64::from_le_bytes(
        bytes.try_into().map_err(|_| Error::InvalidHead)?,
    ))
}

#[cfg(any(feature = "durable-sqlite", feature = "durable-postgres"))]
fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 512 && !id.contains('\0')
}
