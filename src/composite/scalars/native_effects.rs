//! Select and emit the supported subset of ordered host primitives.
use super::super::native::{CpuArtifact, Sites};
use super::{
    ExecutionFailure, HostOp, Kind, Plan, ScalarOp, Step, StreamOp, TextOp, tables::TableOp,
};
use crate::modules::{Capability, EffectGrants, Linked, ProcessOp};
use std::{collections::BTreeSet, fmt::Write};

pub(super) fn supports(op: &ScalarOp) -> bool {
    matches!(
        op,
        ScalarOp::Host(
            HostOp::Process(ProcessOp::Args | ProcessOp::PathFromNative | ProcessOp::PathFromText)
                | HostOp::Print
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
        )
    )
}

pub(super) fn word_report(step: &Step, input: &Kind) -> bool {
    matches!(
        step.op,
        ScalarOp::Text(TextOp::Table(TableOp::SerializeSorted), _)
    ) && matches!(input, Kind::Map(key, item) if **key == Kind::String && item.integer())
}

impl Plan {
    pub(crate) fn ordered_rust(
        &self,
        linked: &Linked,
        packages: &[EffectGrants],
    ) -> Result<CpuArtifact, ExecutionFailure> {
        let unsupported = |operation: &str, message| {
            ExecutionFailure::unsupported_target(operation, "cpu", message)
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
        for step in &self.steps {
            if matches!(
                step.op,
                ScalarOp::Host(..)
                    | ScalarOp::Stream(_)
                    | ScalarOp::WithFile { .. }
                    | ScalarOp::ReadUpTo { .. }
                    | ScalarOp::Task(..)
                    | ScalarOp::TaskGroup(_)
                    | ScalarOp::Channel(..)
                    | ScalarOp::Origin(_)
                    | ScalarOp::Contract { .. }
            ) && !supports(&step.op)
            {
                let operation = step.op.name();
                let mut failure = unsupported(
                    operation,
                    format!("{operation} is unavailable in ordered CPU builds"),
                );
                failure.declaration = step.origin.clone().map(Box::new);
                failure.call = step.call.clone().map(Box::new);
                return Err(linked.execution_failure(failure));
            }
        }
        self.rust_with_bindings(&Sites(Some(linked)), Some(packages))
            .map_err(|message| unsupported(self.first_intrinsic(), message))
    }
}

pub(super) fn emit_step(code: &mut String, step: &Step, site: &str) {
    let src = step.src;
    let expr = match step.op {
        ScalarOp::Host(HostOp::Process(ProcessOp::Args), _) => {
            format!("ordered::args(host, {site})")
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
        _ => unreachable!("validated ordered native primitive"),
    };
    code.push_str(&expr);
}

pub(super) fn include_host(artifact: &mut CpuArtifact) {
    artifact.include("ordered_bindings", &[
        "\ntype IoDiagnostic = NativeFailure;\nmod modules {\n",
        include_str!("native_host_runtime.rs"),
        "\npub(crate) use bounded_read::{DEFAULT_READ_LIMIT, ReadOutput, ReadRequest};\nmod bounded_read {\n",
        include_str!("../../modules/bounded_read.rs"),
        "\n}\npub(crate) use file_write::write_all;\nmod file_write {\n",
        include_str!("../../modules/file_write.rs"),
        "\n}\nmod directory_provider {\n",
        include_str!("../../modules/directory_provider.rs"),
        "\n}\nmod directory_atomic {\n",
        include_str!("../../modules/directory_provider/atomic.rs"),
        "\n}\n}\nmod streams { pub(crate) use super::scalar::ordered::Stream; }\n",
    ]);
    emit_libc(&mut artifact.rust);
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
    code.push_str("\nextern crate self as libc;\nuse std::ffi::{c_int, c_long, c_ulong};\n");
    macro_rules! constants {
        ($ty:ident; $($name:ident),* $(,)?) => {
            $(writeln!(code, "const {}: {} = {};", stringify!($name), stringify!($ty), libc::$name).unwrap();)*
        };
    }
    constants!(c_int; O_DIRECTORY, O_CLOEXEC, O_RDONLY, O_WRONLY, O_CREAT, O_EXCL,
        ENOENT, EACCES, EPERM, EXDEV, ELOOP, EAGAIN, EISDIR, ENOTDIR, EBUSY, EIO);
    constants!(u64; RESOLVE_BENEATH, RESOLVE_NO_SYMLINKS, RESOLVE_NO_XDEV);
    constants!(c_long; SYS_openat2, SYS_getrandom);
    constants!(c_ulong; FS_IOC_GETFLAGS);
    assert_eq!(offset_of!(libc::statfs, f_type), 0);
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
        unsafe extern "C" {
            fn syscall(number: c_long, ...) -> c_long;
            fn close(fd: c_int) -> c_int;
            fn fstatfs(fd: c_int, stat: *mut statfs) -> c_int;
            fn ioctl(fd: c_int, request: c_ulong, ...) -> c_int;
            fn renameat(from_fd: c_int, from: *const std::ffi::c_char,
                        to_fd: c_int, to: *const std::ffi::c_char) -> c_int;
            fn unlinkat(fd: c_int, name: *const std::ffi::c_char, flags: c_int) -> c_int;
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
                "\nmod words {\n",
                include_str!("streams/words.rs"),
                "\n}\n",
                include_str!("native_word_runtime.rs"),
            ],
        );
        emit_unicode(&mut artifact.rust);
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

fn emit_unicode(code: &mut String) {
    use icu_casemap::CaseMapper;
    use icu_locale_core::LanguageIdentifier;
    use icu_properties::{
        CodePointSetData,
        props::{CaseIgnorable, Cased},
    };
    for (name, property) in [
        ("cased", CodePointSetData::new::<Cased>()),
        ("case_ignorable", CodePointSetData::new::<CaseIgnorable>()),
    ] {
        let ranges = property
            .iter_ranges()
            .map(|range| format!("{}..={}", range.start(), range.end()))
            .collect::<Vec<_>>()
            .join(" | ");
        writeln!(
            code,
            "fn {name}(ch: char) -> bool {{ matches!(ch as u32, {ranges}) }}"
        )
        .unwrap();
    }
    code.push_str("fn lowercase_scalar(ch: char) -> Option<&'static str> {\nSome(match ch {\n");
    let mapper = CaseMapper::new();
    for ch in (0..=0x10ffff).filter_map(char::from_u32) {
        let mut buf = [0; 4];
        let original: &str = ch.encode_utf8(&mut buf);
        let lower = mapper.lowercase_to_string(original, &LanguageIdentifier::UNKNOWN);
        if lower != original {
            writeln!(code, "{ch:?} => {lower:?},").unwrap();
        }
    }
    code.push_str("_ => return None,\n})\n}\n");
}

pub(super) fn driver(
    artifact: &mut CpuArtifact,
    plan: &Plan,
    sites: &Sites<'_>,
    packages: &[EffectGrants],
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
            artifact.runtime_components.insert(match capability {
                Capability::ReadText => "directory_bounded_read",
                Capability::ReadFile => "directory_file_stream",
                Capability::ReplaceFileAtomic => "directory_atomic_replacement",
                Capability::Arguments => "process_arguments",
                Capability::Stdout => "process_stdout",
                _ => unreachable!("validated ordered native capability"),
            });
        }
    }
    let reserve_staging = seen.contains(&Capability::ReplaceFileAtomic);
    let code = &mut artifact.rust;
    code.push_str("Ok(())\n}\n}\nconst PACKAGES: &[modules::PackageCeiling] = &[\n");
    for package in packages {
        let (reads, writes, args, stdout) = package.native_ceiling();
        let keys = |grants: &BTreeSet<std::ffi::OsString>| {
            grants
                .iter()
                .map(|name| format!("&{:?}", name.as_encoded_bytes()))
                .collect::<Vec<_>>()
                .join(", ")
        };
        writeln!(code, "modules::PackageCeiling {{ reads: &[{}], writes: &[{}], args: {args}, stdout: {stdout} }},",
            keys(reads), keys(writes)).unwrap();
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
