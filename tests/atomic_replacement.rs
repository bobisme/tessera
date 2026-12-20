use tessera::modules::{Capability, EffectBindings, EffectGrants, EffectProvider, Project};

const INPUT: &str = r#"["checkpoint",[0,255,1]]"#;

fn linked(root: &std::path::Path) -> tessera::modules::Linked {
    let source = root.join("app.tes");
    std::fs::write(
        &source,
        include_str!("fixtures/provider-grants/replace-file.tes"),
    )
    .unwrap();
    Project::load(source.to_str().unwrap())
        .unwrap()
        .link()
        .unwrap()
}

#[test]
fn virtual_files_do_not_supply_atomic_replacement() {
    use tessera::modules::VirtualProvider;
    use tessera::simulation::{self, Budgets, Config, ProviderVersion, World};

    let fixture = tempfile::tempdir().unwrap();
    let linked = linked(fixture.path());
    let plan = linked.ordered_plan().unwrap().unwrap();
    let mut provider = VirtualProvider::default().with_file("checkpoint", "old");
    let write = EffectGrants::default().write("checkpoint");
    let mut bindings = EffectBindings::new(&mut provider, &write, &write, &write);
    let failure = plan.run(INPUT, false, &mut bindings).unwrap_err();
    assert_eq!(failure.class, tessera::FailureClass::MissingProvider);
    assert_eq!(failure.operation.as_deref(), Some("fs.replace_atomic"));
    assert_eq!(provider.file("checkpoint"), Some("old"));

    let sim_plan = simulation::compile(&linked).unwrap();
    let mut config = Config::new(
        0,
        Budgets {
            fuel: 100,
            events: 10,
            horizon: 0,
        },
    );
    config.providers.insert(ProviderVersion::TextFilesV1);
    config.files.insert("checkpoint".into(), "old".into());
    let mut world = World::new(config);
    let outcome = world
        .run(&sim_plan, INPUT, false, &write, &write, &write)
        .unwrap_err();
    assert!(matches!(outcome, simulation::Stop::Failed(error)
        if error.class == tessera::FailureClass::MissingProvider));
    assert_eq!(world.file("checkpoint"), Some("old"));
}

#[test]
fn ordered_result_keeps_the_post_rename_uncertainty() {
    use std::{ffi::OsStr, fs};
    use tessera::modules::{IoError, ProviderError, ScopedFile};

    struct ReleaseFailed;

    impl ScopedFile for ReleaseFailed {
        fn read_up_to(&mut self, _: u64) -> Result<Vec<u8>, ProviderError> {
            unreachable!("the fixture never reads the scoped file")
        }

        fn release(self: Box<Self>) -> Result<(), ProviderError> {
            Err(IoError::Unavailable.into())
        }
    }

    struct SyncFailed;
    impl EffectProvider for SyncFailed {
        fn supports(&self, capability: Capability) -> bool {
            matches!(
                capability,
                Capability::ReplaceFileAtomic | Capability::ReadFile
            )
        }

        fn open_read(&mut self, path: &OsStr) -> Result<Box<dyn ScopedFile>, ProviderError> {
            assert_eq!(path, "checkpoint");
            Ok(Box::new(ReleaseFailed))
        }

        fn replace_file_atomic(&mut self, path: &str, bytes: &[u8]) -> Result<(), ProviderError> {
            assert_eq!(path, "checkpoint");
            assert_eq!(bytes, [0, 255, 1]);
            Err(IoError::CommitDurabilityUnknown.into())
        }
    }

    let fixture = tempfile::tempdir().unwrap();
    let linked = linked(fixture.path());
    let plan = linked.ordered_plan().unwrap().unwrap();
    let write = EffectGrants::default().write("checkpoint");
    let mut provider = SyncFailed;
    let mut bindings = EffectBindings::new(&mut provider, &write, &write, &write);
    let output = plan.run(INPUT, false, &mut bindings).unwrap().0;
    assert_eq!(output, "⟨result: Err(CommitDurabilityUnknown)⟩");

    let entry = fixture.path().join("scoped.tes");
    fs::write(
        &entry,
        r#"use std.fs (withFile, replaceFileAtomic)
main(path, bytes) : String × Bytes → Result Unit IOError ←
  withFile(path, ReadOnly, file ↦ replaceFileAtomic(path, bytes))
"#,
    )
    .unwrap();
    let scoped = Project::load(&entry).unwrap().link().unwrap();
    let plan = scoped.ordered_plan().unwrap().unwrap();
    let grants = write.read("checkpoint");
    let mut bindings = EffectBindings::new(&mut provider, &grants, &grants, &grants);
    let failure = plan.run_entry(INPUT, false, &mut bindings).unwrap_err();
    assert_eq!(failure.operation.as_deref(), Some("replaceFileAtomic"));
    assert!(failure.message.contains("CommitDurabilityUnknown"));
    assert_eq!(failure.cleanup().len(), 1);
    assert_eq!(
        failure.cleanup()[0].operation.as_deref(),
        Some("withFile.release")
    );
}

#[cfg(target_os = "linux")]
#[test]
fn linux_replacement_requires_opt_in_and_exact_destination_grants() {
    use std::{fs, fs::File, io::ErrorKind, os::unix::fs::symlink};
    use tessera::modules::{DirectoryProvider, IoError, ProviderError};

    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path().join("root");
    fs::create_dir_all(root.join("nested")).unwrap();
    let outside = fixture.path().join("outside");
    fs::write(&outside, b"outside").unwrap();
    symlink(&outside, root.join("checkpoint")).unwrap();
    let grant = EffectGrants::default().write("checkpoint");
    let denied = EffectGrants::default();
    let linked = linked(fixture.path());
    let plan = linked.ordered_plan().unwrap().unwrap();
    let mut provider = match DirectoryProvider::new(File::open(&root).unwrap()) {
        Ok(provider) => provider,
        Err(error) if error.kind() == ErrorKind::Unsupported => return,
        Err(error) => panic!("{error}"),
    };
    let mut bindings = EffectBindings::new(&mut provider, &grant, &grant, &grant);
    let failure = plan.run(INPUT, false, &mut bindings).unwrap_err();
    assert_eq!(failure.class, tessera::FailureClass::MissingProvider);

    let mut provider = match provider.with_atomic_replacement() {
        Ok(provider) => provider,
        Err(error) if error.kind() == ErrorKind::Unsupported => return,
        Err(error) => panic!("{error}"),
    };
    for (operator, package, delegated) in [
        (&denied, &grant, &grant),
        (&grant, &denied, &grant),
        (&grant, &grant, &denied),
    ] {
        let mut bindings = EffectBindings::new(&mut provider, operator, package, delegated);
        let output = plan.run(INPUT, false, &mut bindings).unwrap().0;
        assert_eq!(output, "⟨result: Err(Denied)⟩");
        assert!(root.join("checkpoint").is_symlink());
    }

    let renamed = fixture.path().join("original-root");
    fs::rename(&root, &renamed).unwrap();
    fs::create_dir(&root).unwrap();
    fs::write(root.join("checkpoint"), b"replacement root").unwrap();
    let mut bindings = EffectBindings::new(&mut provider, &grant, &grant, &grant);
    let output = plan.run(INPUT, false, &mut bindings).unwrap().0;
    assert_eq!(output, "⟨result: Ok(())⟩");
    assert_eq!(
        fs::read(root.join("checkpoint")).unwrap(),
        b"replacement root"
    );
    assert_eq!(fs::read(renamed.join("checkpoint")).unwrap(), [0, 255, 1]);
    assert_eq!(fs::read(outside).unwrap(), b"outside");

    for target in ["nested/checkpoint", "../outside", ".7317-other"] {
        assert!(matches!(
            provider.replace_file_atomic(target, b"denied"),
            Err(ProviderError::Modeled(IoError::Denied))
        ));
    }
    assert!(matches!(
        provider.write_text(".7317-other", "denied"),
        Err(ProviderError::Modeled(IoError::Denied))
    ));
    assert_eq!(fs::read_dir(&renamed).unwrap().count(), 2);
}

#[cfg(target_os = "linux")]
#[test]
fn atomic_replacement_uses_the_exact_native_key_while_a_reader_is_scoped() {
    use std::{
        ffi::{OsStr, OsString},
        fs,
        fs::File,
        io::ErrorKind,
        os::unix::ffi::OsStringExt,
    };
    use tessera::modules::{DirectoryProvider, ProviderError, ScopedFile};

    struct DirectoryWithArgs {
        directory: DirectoryProvider,
        native: OsString,
    }

    impl EffectProvider for DirectoryWithArgs {
        fn supports(&self, capability: Capability) -> bool {
            capability == Capability::Arguments || self.directory.supports(capability)
        }

        fn args(&mut self) -> Result<Vec<OsString>, ProviderError> {
            Ok(vec![self.native.clone()])
        }

        fn open_read(&mut self, path: &OsStr) -> Result<Box<dyn ScopedFile>, ProviderError> {
            self.directory.open_read(path)
        }

        fn replace_native_file_atomic(
            &mut self,
            path: &OsStr,
            bytes: &[u8],
        ) -> Result<(), ProviderError> {
            self.directory.replace_native_file_atomic(path, bytes)
        }
    }

    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path().join("root");
    fs::create_dir(&root).unwrap();
    let directory = match DirectoryProvider::new(File::open(&root).unwrap())
        .and_then(DirectoryProvider::with_atomic_replacement)
    {
        Ok(provider) => provider,
        Err(error) if error.kind() == ErrorKind::Unsupported => return,
        Err(error) => panic!("{error}"),
    };
    let native = OsString::from_vec(b"checkpoint\xff".to_vec());
    fs::write(root.join(&native), b"old").unwrap();
    fs::write(root.join("checkpoint�"), b"different").unwrap();
    let mut provider = DirectoryWithArgs {
        directory,
        native: native.clone(),
    };
    let entry = fixture.path().join("native.tes");
    fs::write(
        &entry,
        r#"use std.cli (args)
use std.fs (withFile, readUpTo, replaceFileAtomic)
use std.path (fromNative)
main(bytes) : Bytes → Result Bytes IOError ←
  argv ← args()?
  path ← fromNative(argv[0])
  withFile(path, ReadOnly, file ↦ replaceThenRead(path, bytes, file))

replaceThenRead(path, bytes, file) ←
  _ ← replaceFileAtomic(path, bytes)?
  readUpTo(3, file)
"#,
    )
    .unwrap();
    let linked = Project::load(&entry).unwrap().link().unwrap();
    let plan = linked.ordered_plan().unwrap().unwrap();
    let read = EffectGrants::default().args().read_native(&native);
    let lossy = read.clone().write("checkpoint�");
    let exact = read.write_native(&native);
    let mut bindings = EffectBindings::new(&mut provider, &exact, &lossy, &exact);
    assert_eq!(
        plan.run("[[0,255]]", false, &mut bindings).unwrap().0,
        "⟨result: Err(Denied)⟩"
    );
    assert_eq!(fs::read(root.join(&native)).unwrap(), b"old");
    let mut bindings = EffectBindings::new(&mut provider, &exact, &exact, &exact);
    assert_eq!(
        plan.run("[[0,255]]", false, &mut bindings).unwrap().0,
        "⟨result: Ok([111, 108, 100])⟩"
    );
    assert_eq!(fs::read(root.join(native)).unwrap(), [0, 255]);
    assert_eq!(fs::read(root.join("checkpoint�")).unwrap(), b"different");
}
