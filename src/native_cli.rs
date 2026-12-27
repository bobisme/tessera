use std::{path::Path, time::Duration};
use tessera::{
    ExecutionFailure,
    modules::{BuildBackend, BuildSettings, Linked},
    native_build::{self, Backend, Runtime, refusal},
    native_link::LinkerChoice,
};
mod tasks;

pub(super) struct Options {
    /// A native backend, or none for Rust.
    pub(super) backend: Option<Backend>,
    choice: Choice,
    pub(super) timings: bool,
    fuse: bool,
    snapshots: bool,
    effects: bool,
    tasks: bool,
    runtime_dir: Option<String>,
    runtime_requirement: Option<String>,
    dump_ssa: Option<String>,
    /// The default if it is not given.
    linker: Option<LinkerChoice>,
    symbols: bool,
    no_large_int: bool,
    /// What the package says.
    large_int: bool,
}

/// What `--release` and `--backend` say.
pub(super) struct Choice {
    /// None for Rust, or if neither is given.
    backend: Option<Backend>,
    named: bool,
    release: bool,
}

impl Choice {
    pub(super) fn take(args: &mut Vec<String>) -> Result<Self, String> {
        let release = args.extract_if(.., |arg| arg == "--release").count();
        if release > 1 {
            return Err("duplicate --release".into());
        }
        let named = super::build_option(args, "--backend")?;
        let backend = match named.as_deref() {
            None if release == 1 => Some(Backend::Llvm),
            Some(name @ ("rust" | "cranelift")) if release == 1 => {
                return Err(format!(
                    "--release builds with LLVM and cannot be combined with --backend {name}"
                ));
            }
            None | Some("rust") => None,
            Some("cranelift") => Some(Backend::Cranelift),
            Some("llvm") => Some(Backend::Llvm),
            Some(name) => {
                return Err(format!(
                    "unknown build backend {name:?}; expected rust, cranelift or llvm"
                ));
            }
        };
        Ok(Self {
            backend,
            named: release == 1 || named.is_some(),
            release: release == 1,
        })
    }

    /// The backend, or none for Rust. If no option names one, it is what the
    /// package asks for, or the default.
    pub(super) fn or(&self, setting: Option<BuildBackend>) -> Option<Backend> {
        if self.named {
            return self.backend;
        }
        match setting {
            None => Backend::DEFAULT,
            Some(BuildBackend::Rust) => None,
            Some(BuildBackend::Cranelift) => Some(Backend::Cranelift),
            Some(BuildBackend::Llvm) => Some(Backend::Llvm),
        }
    }
}

impl Options {
    pub(super) fn take(args: &mut Vec<String>) -> Result<Self, ExecutionFailure> {
        let choice = Choice::take(args)?;
        let tasks = tasks::take(args)?;
        let runtime_dir = super::build_option(args, "--runtime-dir")?;
        let runtime_requirement = super::build_option(args, "--runtime-requirement")?;
        let dump_ssa = super::build_option(args, "--dump-ssa")?;
        let linker = super::build_option(args, "--linker")?;
        let linker = match linker.as_deref() {
            None => None,
            Some("auto") => Some(LinkerChoice::Auto),
            Some("mold") => Some(LinkerChoice::Mold),
            Some("system") => Some(LinkerChoice::System),
            Some("builtin") => Some(LinkerChoice::Builtin),
            Some(name) => {
                return Err(format!(
                    "unknown linker {name:?}; expected auto, mold, system or builtin"
                )
                .into());
            }
        };
        let timings = args.extract_if(.., |arg| arg == "--build-timings").count();
        let fuse = args.extract_if(.., |arg| arg == "--native-fusion").count();
        let snapshots = args
            .extract_if(.., |arg| arg == "--native-snapshots")
            .count();
        let effects = args.extract_if(.., |arg| arg == "--native-effects").count();
        if effects > 1 {
            return Err("duplicate --native-effects".into());
        }
        if effects != 0 && (fuse != 0 || snapshots != 0) {
            return Err(
                "--native-effects cannot be combined with --native-fusion or --native-snapshots"
                    .into(),
            );
        }
        if snapshots > 1 {
            return Err("duplicate --native-snapshots".into());
        }
        if snapshots != 0 && fuse != 0 {
            return Err("--native-snapshots and --native-fusion cannot be combined".into());
        }
        if fuse > 1 {
            return Err("duplicate --native-fusion".into());
        }
        let symbols = args.extract_if(.., |arg| arg == "--symbols").count();
        if symbols > 1 {
            return Err("duplicate --symbols".into());
        }
        let no_large_int = args.extract_if(.., |arg| arg == "--no-large-int").count();
        if no_large_int > 1 {
            return Err("duplicate --no-large-int".into());
        }
        if timings > 1 {
            return Err("duplicate --build-timings".into());
        }
        Ok(Self {
            backend: choice.backend,
            choice,
            runtime_dir,
            runtime_requirement,
            dump_ssa,
            linker,
            symbols: symbols == 1,
            no_large_int: no_large_int == 1,
            large_int: true,
            timings: timings == 1,
            fuse: fuse == 1,
            snapshots: snapshots == 1,
            effects: effects == 1,
            tasks,
        })
    }

    /// The option that chose this backend, for messages.
    pub(super) fn chosen_by(&self, backend: Backend) -> String {
        if self.choice.release {
            "--release".into()
        } else {
            format!("--backend {}", backend.name())
        }
    }

    /// Take the backend that the package asks for, or the default, unless an
    /// option names one.
    pub(super) fn prefer(&mut self, settings: BuildSettings) {
        self.backend = self.choice.or(settings.backend);
        self.large_int = settings.large_int.unwrap_or(true);
    }

    /// Refuse options that the Rust backend does not have. Some builds are
    /// `only_rust`, whatever the options say.
    pub(super) fn check(&self, only_rust: bool) -> Result<(), ExecutionFailure> {
        if self.backend.is_some() {
            return Ok(());
        }
        let native = [
            (self.tasks, "--native-tasks requires"),
            (self.linker.is_some(), "--linker requires"),
            (self.symbols, "--symbols requires"),
            (self.no_large_int, "--no-large-int requires"),
            (self.effects, "--native-effects requires"),
            (self.snapshots, "--native-snapshots requires"),
            (self.fuse, "--native-fusion requires"),
            (
                self.runtime_dir.is_some()
                    || self.runtime_requirement.is_some()
                    || self.dump_ssa.is_some(),
                "--runtime-dir, --runtime-requirement and --dump-ssa require",
            ),
        ];
        match native.into_iter().find(|(given, _)| *given) {
            Some((_, option)) => Err(if only_rust {
                format!(
                    "{option} a native build, and this target, profile or training always uses Rust"
                )
            } else if self.choice.named || Backend::DEFAULT.is_none() {
                format!("{option} --backend cranelift or llvm")
            } else {
                format!("{option} --backend cranelift or llvm; tessera.toml chooses rust")
            }
            .into()),
            None => Ok(()),
        }
    }

    pub(super) fn build(
        &self,
        linked: &Linked,
        source: &str,
        destination: &str,
        inventory: bool,
        source_time: Duration,
        rust: impl FnOnce() -> Option<String>,
    ) -> Result<String, ExecutionFailure> {
        let backend = self.backend.expect("native backend was selected");
        let runtime = match (&self.runtime_dir, &self.runtime_requirement) {
            (None, None) => Runtime::Contained,
            (Some(directory), Some(requirement)) => Runtime::Package {
                directory: Path::new(directory),
                requirement: Path::new(requirement),
            },
            (Some(_), None) => {
                return Err(
                    "--runtime-dir needs --runtime-requirement FILE from the trusted distribution"
                        .into(),
                );
            }
            (None, Some(_)) => return Err("--runtime-requirement needs --runtime-dir DIR".into()),
        };
        let source_path = Path::new(source);
        let root = if source_path.is_dir() {
            Some(source_path)
        } else {
            source_path.parent()
        };
        let root = root.and_then(|path| {
            let path = if path.as_os_str().is_empty() {
                Path::new(".")
            } else {
                path
            };
            path.canonicalize().ok()
        });
        let build = if self.tasks {
            native_build::build_tasks
        } else if self.effects {
            native_build::build_effects
        } else if self.snapshots {
            native_build::build_snapshots
        } else if self.fuse {
            native_build::build_fused
        } else {
            native_build::build
        };
        let (report, duration) = build(
            linked,
            &native_build::Options {
                backend,
                destination: Path::new(destination),
                runtime,
                dump_ssa: self.dump_ssa.as_deref().map(Path::new),
                source_root: root.as_deref(),
                linker: self.linker.unwrap_or_default(),
                symbols: self.symbols,
                large_ints: self.large_int && !self.no_large_int,
            },
        )
        .map_err(|failure| {
            if !refusal::of_program(&failure) {
                return failure;
            }
            // Without its flag this build may work, so Rust is not the way out.
            let flag = [
                (self.fuse, "--native-fusion"),
                (self.snapshots, "--native-snapshots"),
            ];
            let flag = flag.into_iter().find_map(|(set, flag)| set.then_some(flag));
            let flag = flag.filter(|_| refusal::of_effects(&failure));
            let rust = if flag.is_none() { rust() } else { None };
            let refused = refusal::Refused {
                linked,
                source,
                flag,
                rust,
            };
            refused.explain(failure)
        })?;
        if self.timings {
            timings(
                backend.name(),
                &[
                    ("source", source_time),
                    ("lower_verify", duration.lower_verify),
                    ("runtime_validate", duration.runtime_validate),
                    ("toolchain_probe", duration.toolchain_probe),
                    ("object_emit", duration.object_emit),
                    ("metadata_write", duration.metadata_write),
                    ("link_publish", duration.link_publish),
                ],
            );
        }
        if !inventory {
            let built = format!(
                "Built {destination} with the {} linker",
                report.linker.name()
            );
            let more = report.large_ints.line();
            return Ok(more.map_or(built.clone(), |line| format!("{built}\n{line}")));
        }
        let uses = |names: &[&str]| report.host_effects.iter().any(|name| names.contains(name));
        let storage = crate::native_inventory::directory(&[
            ("read", uses(&["fs.read", "fs.readFile"])),
            ("write", uses(&["fs.write"])),
            ("rename", uses(&["fs.rename"])),
            ("atomic_replace", uses(&["fs.replace_atomic"])),
        ]);
        let mut inventory = serde_json::json!({
            "version": 1,
            "artifact": destination,
            "backend": backend.name(),
            "target": "cpu",
            "os": "linux",
            "arch": "x86_64",
            "target_cpu": "x86-64-baseline",
            "profile": "production",
            "linker": report.linker.name(),
            "runtime_components": report.runtime_components,
            "launcher": report.launcher,
            "large_ints": report.large_ints.json(),
            "elf_interpreter": report.elf_interpreter,
            "system_libraries": report.system_libraries,
            "external_services": [],
            "storage": storage,
        });
        // `--native-tasks` admits no effects.
        let effects = [
            native_build::PROVIDER_COMPONENT,
            native_build::NETWORK_COMPONENT,
        ];
        let acts = effects.contains(&report.launcher) || !report.host_effects.is_empty();
        if acts && !self.tasks {
            inventory["host_effects"] = serde_json::json!(report.host_effects);
        }
        if report
            .host_effects
            .iter()
            .any(|name| name.starts_with("net."))
        {
            inventory["network"] = crate::native_inventory::network();
        }
        Ok(serde_json::to_string_pretty(&inventory)
            .map_err(|e| format!("dependency inventory: {e}"))?)
    }
}

pub(super) fn timings(backend: &str, stages: &[(&str, Duration)]) {
    let report = serde_json::json!({
        "backend": backend,
        "stages_ns": stages.iter().map(|&(stage, elapsed)| (stage, elapsed.as_nanos().min(u128::from(u64::MAX)) as u64))
            .collect::<std::collections::BTreeMap<_, _>>(),
    });
    eprintln!("{report}");
}
