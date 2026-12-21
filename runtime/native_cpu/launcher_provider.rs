//! Standalone ordered stdio invocation for the versioned effect shims.
use super::effects_wire::{CONTROL, Context, STEP, TEXT};
use super::{
    Failure, Options, Rejection, format_result,
    provider_wire::{self as wire, Diagnostic, Provider, ResultLayout},
    stdio::{self, WriteError},
};
use std::{
    ffi::{c_int, c_void},
    io, slice,
};

type Rejected = Rejection<'static>;

unsafe extern "C" {
    fn signal(signal: c_int, handler: usize) -> usize;
}

pub(super) struct Invocation {
    metadata: Provider<'static>,
    granted: u8,
    failure: Option<(usize, Diagnostic<'static>)>,
}

impl Invocation {
    pub(super) fn prepare(
        bytes: &'static [u8],
        slots: usize,
        sites: usize,
        options: &Options<'_>,
    ) -> Result<Self, Rejected> {
        if options.limited() || options.dims.is_some() || options.snapshot.is_some() {
            return Err(Failure::unsupported(
                "run",
                "native-ssa",
                "standalone effects do not support execution limits, dimensions or snapshots",
            )
            .into());
        }
        let metadata = Provider::decode(bytes, slots, sites).ok_or_else(protocol)?;
        let granted = options.grants;
        let (message, json) = metadata.preflight[usize::from(granted)];
        if !json.is_empty() {
            return Err(Rejection::Static { message, json });
        }
        // Our C entry bypasses Rust's process initialization. Match the
        // production Rust launcher: a closed pipe reports a checked error.
        const SIGPIPE: c_int = 13; // Linux x86-64
        const SIG_IGN: usize = 1;
        const SIG_ERR: usize = usize::MAX;
        if unsafe { signal(SIGPIPE, SIG_IGN) } == SIG_ERR {
            return Err(Failure::internal("could not configure ordered stdio").into());
        }
        Ok(Self {
            metadata,
            granted,
            failure: None,
        })
    }

    pub(super) fn prepare_call(&mut self, args: &mut Vec<u64>) -> Context {
        args.push(0); // Filled once the context is in its final stack location.
        for text in &self.metadata.literals {
            args.extend([text.as_ptr() as u64, text.len() as u64]);
        }
        Context {
            state: (self as *mut Self).cast(),
            dispatch,
        }
    }

    pub(super) fn result_buffer(&self) -> Result<Vec<u64>, Failure<'static>> {
        let size = self.metadata.result.words().max(1);
        let mut result = Vec::new();
        result
            .try_reserve_exact(size)
            .map_err(|_| Failure::internal("host allocator refused native provider results"))?;
        result.resize(size, 0);
        Ok(result)
    }

    pub(super) fn finish(
        self,
        result: &[u64],
        status: u32,
        failure: [u64; 3],
        metadata: &super::Metadata<'static>,
    ) -> Result<String, Rejected> {
        match status {
            0 if self.failure.is_none() => {}
            1 if failure[1..] == [0, 0] => {
                let site = failure[0] as usize;
                let (message, json) = match self.failure {
                    Some((expected, diagnostic)) if expected == site => diagnostic,
                    Some(_) => return Err(protocol().into()),
                    None => metadata.site(site).ok_or_else(protocol)?,
                };
                return Err(Rejection::Static { message, json });
            }
            _ => return Err(protocol().into()),
        }

        let layout = &self.metadata;
        let (unit, returns_result) = match &layout.result {
            ResultLayout::Scalar {
                unit,
                returns_result,
            } => (*unit, *returns_result),
            ResultLayout::Fields(fields) => {
                let mut words = result.iter().copied();
                let mut parts = Vec::with_capacity(fields.len());
                for field in fields {
                    let value = match field.kind {
                        Some(kind) => words
                            .next()
                            .and_then(|word| format_result(kind, word))
                            .ok_or_else(protocol)?,
                        None => "()".to_owned(),
                    };
                    parts.push(format!("{}: {value}", field.name));
                }
                return Ok(format!("⟨{}⟩\n", parts.join(", ")));
            }
        };
        let at = if returns_result {
            match result[0] {
                0 => 1,
                1 => {
                    let word = result[1 + usize::from(!unit)];
                    let (message, json) = error_index(word)
                        .map(|index| layout.entry_errors[index])
                        .filter(|(_, json)| !json.is_empty())
                        .ok_or_else(protocol)?;
                    return Err(Rejection::Static { message, json });
                }
                _ => return Err(protocol().into()),
            }
        } else {
            0
        };
        let value = if unit {
            "()".to_owned()
        } else {
            format_result(metadata.result, result[at]).ok_or_else(protocol)?
        };
        let value = if returns_result {
            format!("Ok({value})")
        } else {
            value
        };
        Ok(format!("⟨result: {value}⟩\n"))
    }

    unsafe fn dispatch(&mut self, transport: u64, args: *const u64) -> [u64; 2] {
        let index = unsafe { args.read() } as usize;
        let Some(site) = self.metadata.sites.get(index) else {
            return [2, 0];
        };
        if transport == CONTROL {
            let frame = unsafe { args.add(1).cast::<[u64; 3]>().read() };
            // The production process provider has no custom step hook.
            return if frame == [STEP, 0, 0] {
                [0, 0]
            } else {
                [2, 0]
            };
        }
        let Some(site) = site.as_ref().filter(|_| transport == TEXT) else {
            return [2, 0];
        };
        let [address, len] = unsafe { args.add(1).cast::<[u64; 2]>().read() };
        let text = if len == 0 {
            ""
        } else {
            if address == 0 || len > isize::MAX as u64 || address.checked_add(len).is_none() {
                return [2, 0];
            }
            // Verified storage loans are live across this synchronous call.
            let bytes = unsafe { slice::from_raw_parts(address as *const u8, len as usize) };
            let Ok(text) = std::str::from_utf8(bytes) else {
                return [2, 0];
            };
            text
        };
        let result = if self.granted & self.metadata.allowed & site.channel == 0 {
            Err(WriteError::Denied)
        } else if site.channel == wire::STDOUT {
            stdio::write_line(&mut io::stdout().lock(), text)
        } else {
            stdio::write_line(&mut io::stderr().lock(), text)
        };
        match result {
            Ok(()) => [0, 0],
            Err(error) if site.modeled => [1, error as u64],
            Err(error) => {
                self.failure = Some((site.failure, site.errors[error as usize - 1]));
                [2, 0]
            }
        }
    }
}

fn error_index(word: u64) -> Option<usize> {
    (1..=3).contains(&word).then(|| word as usize - 1)
}

unsafe extern "C" fn dispatch(state: *mut c_void, transport: u64, args: *const u64, out: *mut u64) {
    let invocation = unsafe { &mut *state.cast::<Invocation>() };
    let result = unsafe { invocation.dispatch(transport, args) };
    unsafe { out.cast::<[u64; 2]>().write(result) };
}

fn protocol() -> Failure<'static> {
    Failure::internal("invalid standalone provider invocation")
}
