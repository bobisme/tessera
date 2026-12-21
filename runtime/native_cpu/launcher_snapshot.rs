//! Request-local scalar collection for instrumented objects.
use super::{Failure, format_result, wire::Kind};
use std::{cell::RefCell, fs::File, io::Write, os::unix::fs::OpenOptionsExt};

struct Event {
    slot: u64,
    kind: Kind,
    bits: u64,
}

struct Buffer {
    events: Vec<Event>,
    limit: usize,
    overflow: bool,
}

thread_local! {
    static ACTIVE: RefCell<Option<Buffer>> = const { RefCell::new(None) };
}

pub(super) struct Capture {
    output: File,
    map: serde_json::Value,
}

impl Capture {
    pub(super) fn start(path: &str, map: &str, slots: usize) -> Result<Self, Failure<'static>> {
        let map = serde_json::from_str(map)
            .map_err(|_| Failure::internal("invalid native snapshot metadata"))?;
        let mut events = Vec::new();
        events
            .try_reserve_exact(slots)
            .map_err(|_| Failure::internal("host allocator refused native snapshots"))?;
        let output = File::options()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path)
            .map_err(|error| Failure::new("diagnostic", "snapshot", format!("{path}: {error}")))?;
        ACTIVE.with(|active| {
            *active.borrow_mut() = Some(Buffer {
                events,
                limit: slots,
                overflow: false,
            })
        });
        Ok(Self { output, map })
    }

    pub(super) fn finish(
        mut self,
        status: u32,
        failure: Option<(u64, &str)>,
    ) -> Result<(), Failure<'static>> {
        let buffer = ACTIVE
            .with(|active| active.borrow_mut().take())
            .expect("active capture");
        if buffer.overflow {
            return Err(Failure::internal(
                "native snapshot exceeded its verified slot count",
            ));
        }
        let mut values = Vec::with_capacity(buffer.events.len());
        for event in buffer.events {
            let value = format_result(event.kind, event.bits)
                .ok_or_else(|| Failure::internal("invalid native snapshot word"))?;
            values.push(serde_json::json!({
                "slot": event.slot,
                "kind": event.kind.stock_name(),
                "value": value,
                "bits": format!("{:016x}", event.bits),
            }));
        }
        let failure = failure
            .map(|(site, json)| {
                serde_json::from_str::<serde_json::Value>(json)
                    .map(|diagnostic| serde_json::json!({ "site": site, "diagnostic": diagnostic }))
                    .map_err(|_| Failure::internal("invalid native snapshot failure metadata"))
            })
            .transpose()?;
        let snapshot = serde_json::json!({
            "version": 1,
            "status": status,
            "locations": self.map,
            "values": values,
            "failure": failure,
        });
        let mut output = std::io::BufWriter::new(&mut self.output);
        serde_json::to_writer(&mut output, &snapshot)
            .map_err(|error| Failure::new("diagnostic", "snapshot", error.to_string()))?;
        output
            .write_all(b"\n")
            .and_then(|()| output.flush())
            .map_err(|error| Failure::new("diagnostic", "snapshot", error.to_string()))
    }
}

unsafe fn record(args: *const u64, kind: Kind) -> u32 {
    ACTIVE.with(|active| {
        if let Some(buffer) = active.borrow_mut().as_mut() {
            // The verified collector signature supplies two initialized words.
            let [slot, bits] = unsafe { args.cast::<[u64; 2]>().read() };
            if slot >= buffer.limit as u64 || buffer.events.len() == buffer.limit {
                buffer.overflow = true;
            } else {
                buffer.events.push(Event { slot, kind, bits });
            }
        }
    });
    0
}

macro_rules! collector {
    ($symbol:ident, $kind:ident) => {
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn $symbol(args: *const u64, _: *mut u64, _: *mut u64) -> u32 {
            unsafe { record(args, Kind::$kind) }
        }
    };
}
collector!(nc_snapshot_i64_v1, I64);
collector!(nc_snapshot_bool_v1, Bool);
collector!(nc_snapshot_f32_v1, F32);
collector!(nc_snapshot_f64_v1, F64);
