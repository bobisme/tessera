#![cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]

#[path = "../runtime/native_cpu/workflow_adapter_v1.rs"]
#[allow(dead_code)]
mod adapter;

#[cfg(all(
    feature = "native-cranelift",
    any(feature = "durable-sqlite", feature = "durable-postgres")
))]
#[path = "../examples/native-runtime-distribution.rs"]
#[allow(dead_code)]
mod distribution;

#[cfg(all(feature = "native-cranelift", feature = "durable-postgres"))]
#[path = "support/postgres.rs"]
#[allow(dead_code)]
mod postgres;

#[cfg(any(feature = "durable-sqlite", feature = "durable-postgres"))]
use adapter::TransitionV1;
use adapter::{AdapterV1, Error, JOURNAL, MAJOR, RequestV1, SIMULATION_TIMERS};
#[cfg(any(feature = "durable-sqlite", feature = "durable-postgres"))]
use std::sync::atomic::{AtomicUsize, Ordering};
#[cfg(any(feature = "durable-sqlite", feature = "durable-postgres"))]
use tessera::observe::Classification;
use tessera::simulation::{Budgets, Config, Limit, Stop, World};

fn request(required: u64) -> RequestV1 {
    RequestV1 {
        major: MAJOR,
        minimum_minor: 0,
        required,
    }
}

#[test]
fn negotiates_before_touching_services_and_uses_real_virtual_timers() {
    assert!(matches!(
        AdapterV1::new(request(JOURNAL), None, None),
        Err(Error::MissingComponent)
    ));
    assert!(matches!(
        AdapterV1::new(request(SIMULATION_TIMERS), None, None),
        Err(Error::MissingComponent)
    ));
    assert!(matches!(
        AdapterV1::new(request(1 << 40), None, None),
        Err(Error::Incompatible)
    ));
    assert!(matches!(
        AdapterV1::new(
            RequestV1 {
                major: 2,
                minimum_minor: 0,
                required: 0
            },
            None,
            None
        ),
        Err(Error::Incompatible)
    ));
    assert!(matches!(
        AdapterV1::new(
            RequestV1 {
                major: MAJOR,
                minimum_minor: 1,
                required: 0
            },
            None,
            None
        ),
        Err(Error::Incompatible)
    ));
    let mut world = World::new(Config::new(
        7,
        Budgets {
            fuel: 100,
            events: 4,
            horizon: 10,
        },
    ));
    {
        let mut adapter =
            AdapterV1::new(request(SIMULATION_TIMERS), None, Some(&mut world)).unwrap();
        let timer = adapter.schedule_timer(2, 5).unwrap().unwrap();
        assert_eq!(timer.tick, 5);
        assert_eq!(adapter.advance_timers().unwrap().unwrap(), vec![timer]);
        adapter.schedule_timer(1, 10).unwrap().unwrap();
        assert!(matches!(
            adapter.advance_timers().unwrap(),
            Err(Stop::Inconclusive(Limit::Horizon { .. }))
        ));
    }
    assert_eq!(world.now(), 5);
}

#[test]
#[cfg(any(feature = "durable-sqlite", feature = "durable-postgres"))]
fn missing_journal_and_secret_never_enter_kernel() {
    static CALLS: AtomicUsize = AtomicUsize::new(0);
    unsafe extern "C" fn called(_: *const u64, _: *mut u64, _: *mut u64) -> u32 {
        CALLS.fetch_add(1, Ordering::SeqCst);
        0
    }
    let mut adapter = AdapterV1::new(request(0), None, None).unwrap();
    let mut input = TransitionV1 {
        workflow_id: "w",
        expected_revision: 0,
        event_id: "e",
        event: 2,
        commands: &[],
        classification: Classification::Secret,
    };
    assert!(matches!(
        unsafe { adapter.apply(called, input) },
        Err(Error::Withheld)
    ));
    input = TransitionV1 {
        workflow_id: "w",
        expected_revision: 0,
        event_id: "e",
        event: 2,
        commands: &[],
        classification: Classification::Public,
    };
    assert!(matches!(
        unsafe { adapter.apply(called, input) },
        Err(Error::MissingComponent)
    ));
    assert_eq!(CALLS.load(Ordering::SeqCst), 0);
}

#[test]
#[cfg(feature = "durable-sqlite")]
fn duplicate_event_never_reexecutes_or_republishes_intents() {
    use tessera::journal::{Commit, Identity, Journal};
    static CALLS: AtomicUsize = AtomicUsize::new(0);
    unsafe extern "C" fn kernel(args: *const u64, result: *mut u64, _: *mut u64) -> u32 {
        CALLS.fetch_add(1, Ordering::SeqCst);
        unsafe { result.write(args.read() + args.add(1).read()) };
        0
    }
    let temp = tempfile::tempdir().unwrap();
    let identity = Identity {
        program: "retry-test/1",
        state_codec: "native-i64/1",
    };
    let mut journal = Journal::create(temp.path().join("journal"), identity).unwrap();
    let mut adapter = AdapterV1::new(request(JOURNAL), Some(&mut journal), None).unwrap();
    let input = || TransitionV1 {
        workflow_id: "w",
        expected_revision: 0,
        event_id: "e",
        event: 2,
        commands: &[],
        classification: Classification::Public,
    };
    let mut invalid = input();
    invalid.workflow_id = "";
    assert!(matches!(
        unsafe { adapter.apply(kernel, invalid) },
        Err(Error::InvalidInput)
    ));
    assert_eq!(CALLS.load(Ordering::SeqCst), 0);
    assert_eq!(
        unsafe { adapter.apply(kernel, input()) }.unwrap(),
        Commit::Applied { revision: 1 }
    );
    assert_eq!(
        unsafe { adapter.apply(kernel, input()) }.unwrap(),
        Commit::AlreadyApplied { revision: 1 }
    );
    assert_eq!(CALLS.load(Ordering::SeqCst), 1);
}

#[cfg(all(
    feature = "native-cranelift",
    any(feature = "durable-sqlite", feature = "durable-postgres")
))]
mod emitted {
    use super::*;
    use adapter::{EntryV1, TransitionV1};
    use std::{
        ffi::{CStr, CString},
        fs,
        os::unix::fs::PermissionsExt,
        path::Path,
        process::Command,
    };
    #[cfg(feature = "durable-sqlite")]
    use tessera::journal::{Command as JournalCommand, Journal};
    use tessera::{
        journal::{Commit, Identity},
        observe::Classification,
    };

    const IDENTITY: Identity<'_> = Identity {
        program: "native-workflow-test/1",
        state_codec: "native-i64/1",
    };

    struct Kernel(*mut libc::c_void);
    impl Drop for Kernel {
        fn drop(&mut self) {
            unsafe { libc::dlclose(self.0) };
        }
    }
    impl Kernel {
        fn load(path: &Path) -> (Self, EntryV1) {
            let path = CString::new(path.as_os_str().as_encoded_bytes()).unwrap();
            let handle = unsafe { libc::dlopen(path.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) };
            if handle.is_null() {
                let error = unsafe { CStr::from_ptr(libc::dlerror()) };
                panic!("dlopen: {error:?}");
            }
            let function = unsafe { libc::dlsym(handle, c"workflow_test_entry".as_ptr()) };
            assert!(
                !function.is_null(),
                "missing entry: {:?}",
                Command::new("nm")
                    .arg("-D")
                    .arg(path.to_str().unwrap())
                    .output()
                    .unwrap()
            );
            (Self(handle), unsafe {
                std::mem::transmute::<*mut libc::c_void, EntryV1>(function)
            })
        }
    }

    // Capture the actual emitter object from the normal native CLI link. The
    // wrapper does not change the command and rejects any Rust/Cargo fallback.
    fn emit(root: &Path, backend: &str) -> (Kernel, EntryV1) {
        let runtime = root.join("runtime");
        fs::create_dir(&runtime).unwrap();
        let requirement = root.join("requirement.json");
        let core =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("runtime/native_cpu/package_core_v1.c");
        fs::write(
            &requirement,
            distribution::build_shared(&runtime, &core, "cc").unwrap(),
        )
        .unwrap();
        let source = root.join("main.tes");
        fs::write(
            &source,
            "main(state, event) : Int × Int → Int ← state + event\n",
        )
        .unwrap();
        let tools = root.join("tools");
        fs::create_dir(&tools).unwrap();
        let cc = tools.join("cc");
        fs::write(
            &cc,
            "#!/bin/sh\nfor arg do\n case \"$arg\" in */kernel.o) cp \"$arg\" \"$CAPTURE\" || exit 1;; esac\ndone\nexec /usr/bin/cc \"$@\"\n",
        )
        .unwrap();
        fs::set_permissions(&cc, fs::Permissions::from_mode(0o755)).unwrap();
        for name in ["rustc", "cargo"] {
            let path = tools.join(name);
            fs::write(&path, "#!/bin/sh\nprintf x >> \"$RUST_MARKER\"\nexit 125\n").unwrap();
            fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
        }
        let path = std::env::join_paths(
            std::iter::once(tools).chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
        )
        .unwrap();
        let object = root.join("captured.o");
        let marker = root.join("rust-invoked");
        let output = Command::new(env!("CARGO_BIN_EXE_tessera"))
            .args(["build"])
            .arg(&source)
            .arg("-o")
            .arg(root.join("app"))
            .args(["--backend", backend, "--runtime-dir"])
            .arg(&runtime)
            .arg("--runtime-requirement")
            .arg(&requirement)
            .env("PATH", path)
            .env("CAPTURE", &object)
            .env("RUST_MARKER", &marker)
            .env("CUDA_VISIBLE_DEVICES", "")
            .output()
            .unwrap();
        assert!(output.status.success(), "{backend}: {output:?}");
        assert!(!marker.exists());
        assert!(object.is_file(), "actual emitter object was not captured");
        let bridge = root.join("bridge.c");
        fs::write(
            &bridge,
            "#include <stdint.h>\nextern uint32_t tessera_fn_0(const uint64_t*,uint64_t*,uint64_t*);\nuint32_t workflow_test_entry(const uint64_t*a,uint64_t*r,uint64_t*f){return tessera_fn_0(a,r,f);}\n",
        )
        .unwrap();
        let shared = root.join("kernel.so");
        let link = Command::new("cc")
            .args(["-shared", "-fPIC", "-o"])
            .arg(&shared)
            .arg(&bridge)
            .arg(&object)
            .output()
            .unwrap();
        assert!(link.status.success(), "{backend}: {link:?}");
        Kernel::load(&shared)
    }

    fn input<'a>(id: &'a str, revision: i64, value: i64) -> TransitionV1<'a> {
        TransitionV1 {
            workflow_id: "order",
            expected_revision: revision,
            event_id: id,
            event: value,
            commands: &[],
            classification: Classification::Public,
        }
    }

    #[test]
    #[cfg(feature = "durable-sqlite")]
    fn actual_emitted_kernels_commit_recover_and_refuse_failures() {
        for backend in distribution::llvm_helper::backends() {
            let temp = tempfile::tempdir().unwrap();
            let (_library, entry) = emit(temp.path(), backend);
            let database = temp.path().join("workflow.sqlite");
            let mut journal = Journal::create(&database, IDENTITY).unwrap();
            {
                let mut adapter =
                    AdapterV1::new(request(JOURNAL), Some(&mut journal), None).unwrap();
                let intents = [JournalCommand {
                    operation_id: "send",
                    payload: b"payload",
                }];
                let mut first = input("one", 0, 7);
                first.commands = &intents;
                assert_eq!(
                    unsafe { adapter.apply(entry, first) }.unwrap(),
                    Commit::Applied { revision: 1 }
                );
                assert_eq!(
                    unsafe { adapter.apply(entry, input("one", 0, 7)) }.unwrap(),
                    Commit::AlreadyApplied { revision: 1 }
                );
                assert!(matches!(
                    unsafe { adapter.apply(entry, input("one", 1, 8)) },
                    Err(Error::Journal(tessera::journal::Error::EventConflict))
                ));
                assert!(matches!(
                    unsafe { adapter.apply(entry, input("two", 0, 1)) },
                    Err(Error::Stale { actual: 1 })
                ));
                let mut secret = input("two", 1, 1);
                secret.classification = Classification::Secret;
                assert!(matches!(
                    unsafe { adapter.apply(entry, secret) },
                    Err(Error::Withheld)
                ));
                assert!(matches!(
                    unsafe { adapter.apply(entry, input("overflow", 1, i64::MAX)) },
                    Err(Error::Kernel { .. })
                ));
                assert_eq!(
                    unsafe { adapter.apply(entry, input("two", 1, 5)) }.unwrap(),
                    Commit::Applied { revision: 2 }
                );
            }
            drop(journal);
            let mut journal = Journal::open(&database, IDENTITY).unwrap();
            let mut adapter = AdapterV1::new(request(JOURNAL), Some(&mut journal), None).unwrap();
            let recovered = adapter.recover().unwrap();
            assert_eq!(recovered.workflows.len(), 1);
            assert_eq!(recovered.workflows[0].revision, 2);
            assert!(recovered.workflows[0].state.ends_with(&12i64.to_le_bytes()));
            assert_eq!(recovered.intents.len(), 1);
            assert_eq!(recovered.intents[0].operation_id, "send");
            assert_eq!(recovered.intents[0].payload, b"payload");
            drop(adapter);
            journal
                .commit(tessera::journal::Transition {
                    workflow_id: "bad",
                    expected_revision: 0,
                    event_id: "bad-event",
                    event: b"input",
                    state: b"wrong-codec",
                    commands: &[],
                })
                .unwrap();
            let mut adapter = AdapterV1::new(request(JOURNAL), Some(&mut journal), None).unwrap();
            assert!(matches!(adapter.recover(), Err(Error::InvalidHead)));
        }
    }

    #[test]
    #[cfg(feature = "durable-postgres")]
    #[ignore = "requires private PostgreSQL fixtures and TESSERA_TEST_POSTGRES_BIN"]
    fn actual_emitted_kernels_commit_and_recover_postgres() {
        use tessera::journal::PostgresJournal;

        let cluster = postgres::Cluster::start();
        for backend in distribution::llvm_helper::backends() {
            let temp = tempfile::tempdir().unwrap();
            let (_library, entry) = emit(temp.path(), backend);
            let schema = format!("native_{backend}");
            let mut journal =
                PostgresJournal::create(&cluster.conninfo(), &schema, IDENTITY).unwrap();
            let mut adapter = AdapterV1::new(request(JOURNAL), Some(&mut journal), None).unwrap();
            assert_eq!(
                unsafe { adapter.apply(entry, input("one", 0, 9)) }.unwrap(),
                Commit::Applied { revision: 1 }
            );
            assert_eq!(
                unsafe { adapter.apply(entry, input("one", 0, 9)) }.unwrap(),
                Commit::AlreadyApplied { revision: 1 }
            );
            drop(journal);
            cluster.restart_immediate();
            let mut journal =
                PostgresJournal::open(&cluster.conninfo(), &schema, IDENTITY).unwrap();
            let mut adapter = AdapterV1::new(request(JOURNAL), Some(&mut journal), None).unwrap();
            let recovered = adapter.recover().unwrap();
            assert_eq!(recovered.workflows.len(), 1);
            assert_eq!(recovered.workflows[0].revision, 1);
            assert!(recovered.workflows[0].state.ends_with(&9i64.to_le_bytes()));
            assert_eq!(
                unsafe { adapter.apply(entry, input("two", 1, 4)) }.unwrap(),
                Commit::Applied { revision: 2 }
            );
        }
    }
}
