//! Select and emit the supported subset of ordered host primitives.
use super::super::native::{CpuArtifact, Sites};
#[cfg(test)]
use super::TaskKernels;
use super::{
    ExecutionFailure, HostOp, Kind, Plan, ScalarOp, Step, StreamOp, TextOp, origins,
    tables::TableOp,
};
use crate::modules::{Capability, EffectGrants, Linked, ProcessOp};
use std::{collections::BTreeSet, fmt::Write};

pub(super) fn supports(op: &ScalarOp) -> bool {
    super::native_tasks::supports(op)
        || matches!(
            op,
            ScalarOp::Host(
                HostOp::Process(
                    ProcessOp::Args
                        | ProcessOp::Decode
                        | ProcessOp::PathFromNative
                        | ProcessOp::PathFromText
                ) | HostOp::Print
                    | HostOp::PrintOrFail
                    | HostOp::TryPrint
                    | HostOp::ReadText
                    | HostOp::TryReadText
                    | HostOp::ReadBytes
                    | HostOp::TryReadBytes
                    | HostOp::ReplaceFileAtomic,
                _
            ) | ScalarOp::Stream(
                StreamOp::File { .. }
                    | StreamOp::Take(_)
                    | StreamOp::Cancel
                    | StreamOp::WordFrequencies(_)
            ) | ScalarOp::WithFile { .. }
                | ScalarOp::ReadUpTo { .. }
        )
}

pub(super) fn word_report(step: &Step, input: &Kind) -> bool {
    matches!(
        step.op,
        ScalarOp::Text(TextOp::Table(TableOp::SerializeSorted), _)
    ) && matches!(input, Kind::Map(key, item) if **key == Kind::String && item.whole())
}

impl Plan {
    pub(crate) fn linked_scalar_rust(
        &self,
        linked: &Linked,
        packages: Option<&[EffectGrants]>,
        replay_only: Option<bool>,
        #[cfg(test)] task_kernels: Option<&TaskKernels>,
    ) -> Result<CpuArtifact, ExecutionFailure> {
        let target = if replay_only.is_some() {
            "cpu-simulation"
        } else {
            "cpu"
        };
        let unsupported = |operation: &str, message| {
            ExecutionFailure::unsupported_target(operation, target, message)
        };
        let sites = Sites(Some(linked));
        let Some(packages) = packages else {
            return self
                .rust(&sites)
                .map_err(|message| unsupported("build", message));
        };
        if !cfg!(all(
            target_os = "linux",
            target_env = "gnu",
            target_arch = "x86_64",
            target_pointer_width = "64"
        )) {
            return Err(unsupported(
                "build",
                "ordered CPU builds require x86-64 GNU/Linux".into(),
            ));
        }
        let structured = self.native_tasks();
        for step in &self.steps {
            let unsupported_scope = matches!(
                &step.op,
                ScalarOp::Origin(op @ origins::Op::Scope { .. }) if !op.native_supported()
            );
            let unsupported_host = matches!(
                step.op,
                ScalarOp::Host(..)
                    | ScalarOp::Stream(_)
                    | ScalarOp::Task(..)
                    | ScalarOp::TaskGroup(_)
                    | ScalarOp::TaskPair(_)
                    | ScalarOp::Channel(..)
            ) && !supports(&step.op);
            let operation = step.op.name();
            let message = if structured && matches!(step.op, ScalarOp::WithFile { .. }) {
                // A lexical file borrow cannot cross the structured runtime's
                // binding boundary. Reject the whole entry before emitting Rust.
                format!(
                    "{operation} is unavailable in standalone CPU entries using the structured runtime"
                )
            } else if replay_only.is_some()
                && matches!(step.op, ScalarOp::Host(HostOp::Network(_), _))
            {
                format!("{operation} is unavailable in {target} builds")
            } else if unsupported_scope || unsupported_host {
                format!("{operation} is unavailable in ordered CPU builds")
            } else {
                continue;
            };
            let mut failure = unsupported(operation, message);
            failure.declaration = step.origin.clone().map(Box::new);
            failure.call = step.call.clone().map(Box::new);
            return Err(linked.execution_failure(failure));
        }
        self.rust_mode(
            &sites,
            Some(packages),
            replay_only,
            None,
            #[cfg(test)]
            task_kernels,
        )
        .map_err(|message| unsupported(self.first_intrinsic(), message))
    }
}

pub(super) fn emit_step(code: &mut String, step: &Step, site: &str) {
    let src = step.src;
    let expr = match step.op {
        ScalarOp::Host(HostOp::Process(ProcessOp::Args), _) => {
            format!("ordered::args(host, {site})")
        }
        ScalarOp::Host(HostOp::Process(ProcessOp::Decode), _) => {
            format!("ordered::decode(&v{src}, {site})")
        }
        ScalarOp::Host(HostOp::Process(ProcessOp::PathFromNative), _) => {
            format!("ordered::from_native(&v{src})")
        }
        ScalarOp::Host(HostOp::Process(ProcessOp::PathFromText), _) => {
            format!("ordered::from_text(&v{src})")
        }
        ScalarOp::Host(HostOp::Print | HostOp::TryPrint, _) => {
            format!("ordered::print(host, &v{src}, {site})")
        }
        ScalarOp::Host(HostOp::PrintOrFail, _) => {
            format!("ordered::print_or_fail(host, &v{src}, {site})?")
        }
        ScalarOp::Host(HostOp::ReplaceFileAtomic, [Some(bytes), _]) => {
            format!("ordered::replace(host, &v{src}, &v{bytes}, {site})")
        }
        ScalarOp::Host(
            op
            @ (HostOp::ReadText | HostOp::TryReadText | HostOp::ReadBytes | HostOp::TryReadBytes),
            [limit, _],
        ) => {
            let limit = limit.map_or_else(|| "None".into(), |id| format!("Some(&v{id})"));
            format!(
                "ordered::read(host, &v{src}, {limit}, {}, {}, {site})?",
                op.read_is_text().expect("checked read operation"),
                op.returns_result()
            )
        }
        ScalarOp::Stream(StreamOp::File { count }) => {
            format!("ordered::file(&v{src}, &v{count}, {site})?")
        }
        ScalarOp::Stream(StreamOp::Take(bound)) => {
            format!("ordered::take(host, &v{src}, &v{bound}, {site})?")
        }
        ScalarOp::Stream(StreamOp::Cancel) => format!("ordered::cancel(&v{src}, {site})?"),
        ScalarOp::Stream(StreamOp::WordFrequencies(limits)) => {
            format!("ordered::words(host, &v{src}, &v{limits}, {site})?")
        }
        ScalarOp::ReadUpTo { scope } => {
            format!("ordered::read_up_to(file_{scope}, &v{src}, {site})?")
        }
        _ => unreachable!("validated ordered native primitive"),
    };
    code.push_str(&expr);
}

pub(super) fn include_host(artifact: &mut CpuArtifact, plan: &Plan, simulation: bool) {
    artifact.include("ordered_bindings", &[
        "\ntype IoDiagnostic = NativeFailure;\nmod modules {\n",
        include_str!("native_host_runtime.rs"),
        "\npub(crate) use bounded_read::{DEFAULT_READ_LIMIT, ReadOutput, ReadRequest};\nmod bounded_read {\n",
        include_str!("../../modules/bounded_read.rs"),
        "\n}\npub(crate) mod stop_request {\n",
        include_str!("../../modules/stop_request.rs"),
        "\n}\npub(crate) mod stop {\n",
        if plan.handles_stop() && !simulation {
            include_str!("../../modules/stop.rs")
        } else {
            include_str!("../../modules/no_stop.rs")
        },
        if simulation {
            "\n}\n"
        } else {
            concat!("\n}\nmod poll {\n", include_str!("../../modules/poll.rs"), "\n}\n")
        },
    ]);
    if simulation {
        artifact.include(
            "virtual_effects",
            &[
                "\npub(crate) mod standalone_simulation {\n",
                include_str!("native_simulation_runtime.rs"),
                "\n}\n",
            ],
        );
    } else {
        artifact.rust.push_str(concat!(
            "\npub(crate) use file_write::write_all;\nmod file_write {\n",
            include_str!("../../modules/file_write.rs"),
            "\n}\nmod directory_provider {\n",
            include_str!("../../modules/directory_provider.rs"),
            "\n}\nmod directory_atomic {\n",
            include_str!("../../modules/directory_provider/atomic.rs"),
            "\n}\nmod directory_linux {\n",
            include_str!("../../modules/directory_provider/linux.rs"),
            "\n}\n",
        ));
    }
    if plan.native_network() {
        super::native_tasks::include_network(artifact);
    }
    artifact
        .rust
        .push_str("\n}\nmod streams { pub(crate) use super::scalar::ordered::Stream; }\n");
    if !simulation {
        emit_libc(&mut artifact.rust);
    }
}

// The emitted crate depends only on std and the Linux C ABI. Take constants
// and layout from the same libc target used to build Tessera, never from a
// deployment-time header or a hard-coded host-dependent syscall number.
#[cfg(all(
    target_os = "linux",
    target_env = "gnu",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
fn emit_libc(code: &mut String) {
    use std::mem::{align_of, offset_of, size_of};
    code.push_str(
        "\nextern crate self as libc;\nuse std::ffi::{c_int, c_long, c_short, c_ulong, c_void};\n",
    );
    macro_rules! constants {
        ($ty:ident; $($name:ident),* $(,)?) => {
            $(writeln!(code, "const {}: {} = {};", stringify!($name), stringify!($ty), libc::$name).unwrap();)*
        };
    }
    constants!(c_int; O_DIRECTORY, O_CLOEXEC, O_RDONLY, O_WRONLY, O_CREAT, O_EXCL, O_PATH,
        ENOENT, EACCES, EPERM, EXDEV, ELOOP, EAGAIN, EISDIR, ENOTDIR, EBUSY, EIO, EEXIST,
        EINVAL, ENOSYS, O_NONBLOCK, SIGINT, SIGTERM, SIGHUP, SA_RESTART, SA_ONSTACK,
        CLOCK_MONOTONIC);
    constants!(c_short; POLLIN, POLLOUT);
    constants!(usize; SIG_DFL, SIG_IGN);
    constants!(u64; RESOLVE_BENEATH, RESOLVE_NO_SYMLINKS, RESOLVE_NO_XDEV);
    constants!(c_long; SYS_openat2, SYS_getrandom, PROC_SUPER_MAGIC);
    constants!(c_ulong; FS_IOC_GETFLAGS);
    assert_eq!(offset_of!(libc::statfs, f_type), 0);
    // The struct `sigaction` below.
    assert_eq!(size_of::<libc::sigset_t>(), 128);
    assert_eq!(offset_of!(libc::sigaction, sa_sigaction), 0);
    assert_eq!(offset_of!(libc::sigaction, sa_mask), 8);
    assert_eq!(offset_of!(libc::sigaction, sa_flags), 136);
    assert_eq!(size_of::<libc::sigaction>(), 152);
    writeln!(
        code,
        "
        #[repr(C, align({}))]
        struct statfs {{ pub f_type: c_long, _other: [u8; {}] }}
        ",
        align_of::<libc::statfs>(),
        size_of::<libc::statfs>() - size_of::<libc::c_long>(),
    )
    .unwrap();
    code.push_str(
        r#"
        #[repr(C)]
        struct open_how { pub flags: u64, pub mode: u64, pub resolve: u64 }
        #[repr(C)]
        struct pollfd { pub fd: c_int, pub events: c_short, pub revents: c_short }
        #[repr(C)]
        struct timespec { pub tv_sec: i64, pub tv_nsec: c_long }
        #[repr(C)]
        struct sigaction {
            pub sa_sigaction: usize, pub sa_mask: [u64; 16], pub sa_flags: c_int, pub sa_restorer: usize,
        }
        unsafe extern "C" {
            fn syscall(number: c_long, ...) -> c_long;
            fn close(fd: c_int) -> c_int;
            fn geteuid() -> u32;
            fn openat(fd: c_int, name: *const std::ffi::c_char, flags: c_int, ...) -> c_int;
            fn fstatfs(fd: c_int, stat: *mut statfs) -> c_int;
            fn ioctl(fd: c_int, request: c_ulong, ...) -> c_int;
            fn renameat(from_fd: c_int, from: *const std::ffi::c_char,
                        to_fd: c_int, to: *const std::ffi::c_char) -> c_int;
            fn unlinkat(fd: c_int, name: *const std::ffi::c_char, flags: c_int) -> c_int;
            fn signal(signal: c_int, handler: usize) -> usize;
            fn sigaction(signal: c_int, new: *const sigaction, old: *mut sigaction) -> c_int;
            fn raise(signal: c_int) -> c_int;
            fn getpid() -> c_int;
            fn _exit(status: c_int) -> !;
            fn pipe2(ends: *mut c_int, flags: c_int) -> c_int;
            fn isatty(fd: c_int) -> c_int;
            fn read(fd: c_int, output: *mut c_void, count: usize) -> isize;
            fn write(fd: c_int, input: *const c_void, count: usize) -> isize;
            fn ppoll(fds: *mut pollfd, count: c_ulong, limit: *const timespec,
                     mask: *const c_void) -> c_int;
            fn clock_gettime(clock: c_int, time: *mut timespec) -> c_int;
            fn __errno_location() -> *mut c_int;
        }
    "#,
    );
}

#[cfg(not(all(
    target_os = "linux",
    target_env = "gnu",
    target_arch = "x86_64",
    target_pointer_width = "64"
)))]
fn emit_libc(_: &mut String) {
    unreachable!("ordered native build target checked before emission")
}

pub(super) fn include_scalars(artifact: &mut CpuArtifact, plan: &Plan) {
    artifact.include(
        "ordered_scalar_effects",
        &[
            "\npub(super) mod ordered {\nuse super::word_whitespace;\n",
            include_str!("native_scalar_effects.rs"),
        ],
    );
    if plan
        .steps
        .iter()
        .any(|step| matches!(step.op, ScalarOp::Stream(StreamOp::WordFrequencies(_))))
    {
        artifact.include(
            "utf8_word_stream",
            &[
                "\nuse super::lowercase as lowercase_word;\nmod words {\n",
                include_str!("streams/words.rs"),
                "\n}\n",
                include_str!("native_word_runtime.rs"),
            ],
        );
    }
    if plan
        .steps
        .iter()
        .any(|step| word_report(step, &plan.slots[step.src]))
    {
        artifact.include(
            "word_count_report",
            &[
                "\nmod quote {\n",
                include_str!("json/quote.rs"),
                "\n}\n",
                r#"
pub(super) fn serialize_word_counts(value: &Scalar) -> Scalar {
    use std::fmt::Write;
    let Scalar::Map(counts) = value else { unreachable!("checked report") };
    let mut output = String::from("[");
    for (index, (key, count)) in counts.sorted().into_iter().enumerate() {
        let (Key::String(key), Scalar::Int(count)) = (key, count) else {
            unreachable!("checked word-count entry")
        };
        if index != 0 {
            output.push(',');
        }
        let key = quote::string(&key, usize::MAX).expect("unlimited JSON string");
        write!(output, "[{key},{count}]").unwrap();
    }
    output.push(']');
    Scalar::String(output.into())
}
"#,
            ],
        );
    }
    artifact.rust.push_str("\n}\n");
}

pub(super) fn driver(
    artifact: &mut CpuArtifact,
    plan: &Plan,
    sites: &Sites<'_>,
    packages: &[EffectGrants],
    replay_only: Option<bool>,
) {
    let mut seen = BTreeSet::new();
    artifact.rust.push_str(
        "pub fn preflight(host: &crate::modules::Bindings<'_>) -> Result<(), NativeFailure> {\n",
    );
    for step in &plan.steps {
        for capability in
            Plan::required_capabilities(step).filter(|capability| seen.insert(*capability))
        {
            let site = sites.site(step.op.name(), step.origin.clone(), step.call.clone());
            writeln!(
                artifact.rust,
                "host.require(crate::modules::Capability::{capability:?}, {site})?;"
            )
            .unwrap();
            if replay_only.is_none() {
                artifact.runtime_components.insert(match capability {
                    Capability::ReadText => "directory_bounded_read",
                    Capability::ReadFile => "directory_file_stream",
                    Capability::ReplaceFileAtomic => "directory_atomic_replacement",
                    Capability::Arguments => "process_arguments",
                    Capability::Stdout => "process_stdout",
                    Capability::MonotonicClock | Capability::WallClock | Capability::Timer => {
                        "system_clock"
                    }
                    Capability::NetResolve
                    | Capability::NetConnect
                    | Capability::NetListen
                    | Capability::NetStream => "loopback_network",
                    _ => unreachable!("validated ordered native capability"),
                });
            }
        }
    }
    let reserve_staging = seen.contains(&Capability::ReplaceFileAtomic);
    let code = &mut artifact.rust;
    code.push_str("Ok(())\n}\n}\nconst PACKAGES: &[modules::PackageCeiling] = &[\n");
    for package in packages {
        let (reads, writes, args, stdout) = package.native_ceiling();
        let clock = package.native_clock_ceiling();
        let (connect, listen, resolve) = package.native_network_ceiling();
        let connect = connect
            .iter()
            .map(|target| {
                use crate::modules::NetworkScheme;
                let scheme = match target.scheme {
                    NetworkScheme::Tcp => "tcp",
                    NetworkScheme::Http => "http",
                    NetworkScheme::Https => "https",
                };
                (scheme, target.host.as_str(), target.endpoint.to_string())
            })
            .collect::<Vec<_>>();
        let listen = listen.iter().map(ToString::to_string).collect::<Vec<_>>();
        let resolve = resolve
            .iter()
            .map(|target| (target.host.as_str(), target.port))
            .collect::<Vec<_>>();
        let keys = |grants: &BTreeSet<std::ffi::OsString>| {
            grants
                .iter()
                .map(|name| format!("&{:?}", name.as_encoded_bytes()))
                .collect::<Vec<_>>()
                .join(", ")
        };
        writeln!(code, "modules::PackageCeiling {{ reads: &[{}], writes: &[{}], args: {args}, stdout: {stdout}, clock: {clock:?}, net_connect: &{connect:?}, net_listen: &{listen:?}, net_resolve: &{resolve:?} }},",
            keys(reads), keys(writes)).unwrap();
    }
    if let Some(replay_only) = replay_only {
        code.push_str("];\n");
        // Hash generated code (including source sites, grants and virtual
        // runtime), before the mode-specific launcher makes the profiles differ.
        let identity = blake3::hash(code.as_bytes()).to_hex();
        writeln!(
            code,
            "fn main() -> std::process::ExitCode {{
            modules::standalone_simulation::main({identity:?}, {replay_only}, PACKAGES,
                scalar::preflight, scalar::run)
        }}"
        )
        .unwrap();
        artifact
            .runtime_components
            .insert("standalone_simulation_replay");
        return;
    }
    let input = if plan.inputs.is_empty() {
        "\"\""
    } else {
        "&native_stdin()?"
    };
    writeln!(
        code,
        "];\nfn main() -> std::process::ExitCode {{
        modules::main(PACKAGES, {reserve_staging}, scalar::preflight, |host| {{
            let (output, warnings) = scalar::run({input}, host)?;
            for warning in warnings {{ eprintln!(\"{{warning}}\"); }}
            Ok(output)
        }})
    }}"
    )
    .unwrap();
    artifact.runtime_components.insert("ordered_driver");
}
