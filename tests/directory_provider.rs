use std::{fs, fs::File, io::ErrorKind, path::Path};
use tessera::modules::{
    DirectoryProvider, EffectBindings, EffectGrants, Project, StreamProvider, VirtualProvider,
};

const RENAME: &str = include_str!("fixtures/provider-grants/rename.tes");
const RENAME_INPUT: &str = r#"["source", "destination"]"#;

fn linked(root: &Path, body: &str) -> tessera::modules::Linked {
    let entry = root.join("app.tes");
    fs::write(&entry, body).unwrap();
    Project::load(entry.to_str().unwrap())
        .unwrap()
        .link()
        .unwrap()
}

#[test]
fn rename_preflights_and_requires_both_names_from_every_grant() {
    let fixture = tempfile::tempdir().unwrap();
    let linked = linked(fixture.path(), RENAME);
    let plan = linked.ordered_plan().unwrap().unwrap();
    let source = EffectGrants::default().write("source");
    let destination = EffectGrants::default().write("destination");
    let both = source.clone().write("destination");
    let mut stream = StreamProvider::<Vec<u8>>::new(None);
    let mut bindings = EffectBindings::new(&mut stream, &both, &both, &both);
    let error = plan.run(RENAME_INPUT, false, &mut bindings).unwrap_err();
    assert_eq!(error.class, tessera::FailureClass::MissingProvider);
    assert_eq!(error.operation.as_deref(), Some("fs.rename"));

    let mut world = VirtualProvider::default()
        .with_file("source", "new")
        .with_file("destination", "old");
    for partial in [&source, &destination] {
        for (operator, package, delegated) in [
            (partial, &both, &both),
            (&both, partial, &both),
            (&both, &both, partial),
        ] {
            let mut bindings = EffectBindings::new(&mut world, operator, package, delegated);
            let output = plan.run(RENAME_INPUT, false, &mut bindings).unwrap().0;
            assert_eq!(output, "⟨result: Err(Denied)⟩");
            assert_eq!(world.file("source"), Some("new"));
            assert_eq!(world.file("destination"), Some("old"));
        }
    }

    let mut bindings = EffectBindings::new(&mut world, &both, &both, &both);
    assert_eq!(
        plan.reference(RENAME_INPUT, false, &mut bindings)
            .unwrap()
            .0,
        "⟨result: Ok(())⟩"
    );
    assert_eq!(world.file("source"), None);
    assert_eq!(world.file("destination"), Some("new"));
}

#[test]
fn directory_provider_rejects_a_regular_file_handle() {
    let fixture = tempfile::tempdir().unwrap();
    let file = File::create(fixture.path().join("regular")).unwrap();
    let Err(error) = DirectoryProvider::new(file) else {
        panic!("accepted a file as a directory capability");
    };
    #[cfg(target_os = "linux")]
    assert_eq!(error.kind(), ErrorKind::InvalidInput);
    #[cfg(not(target_os = "linux"))]
    assert_eq!(error.kind(), ErrorKind::Unsupported);
}

#[cfg(target_os = "linux")]
#[path = "support/older_kernel.rs"]
mod older_kernel;

#[cfg(target_os = "linux")]
mod linux {
    use super::{older_kernel::OlderKernel, *};
    use rustix::fs::{CWD, FileType, Mode, RenameFlags, mknodat, renameat_with};
    use std::{
        io::Write,
        os::unix::{
            fs::{PermissionsExt, symlink},
            net::UnixListener,
        },
        process::{Command, Stdio},
        sync::{
            Barrier,
            atomic::{AtomicBool, Ordering::SeqCst},
        },
        thread,
        time::Duration,
    };
    use tessera::modules::{EffectProvider, IoError, ProviderError};

    /// Linux 5.6 and procfs are enough, so a refusal fails the test.
    fn provider(root: &Path) -> DirectoryProvider {
        DirectoryProvider::new(File::open(root).unwrap()).unwrap()
    }

    fn assert_denied<T>(result: Result<T, ProviderError>) {
        assert!(matches!(
            result,
            Err(ProviderError::Modeled(IoError::Denied))
        ));
    }

    #[test]
    fn native_names_and_invalid_file_text_are_distinct() {
        use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
        use tessera::modules::{ReadOutput, ReadRequest};
        let fixture = tempfile::tempdir().unwrap();
        let mut provider = provider(fixture.path());
        let native = OsStr::from_bytes(b"file\xff");
        fs::write(fixture.path().join(native), b"text").unwrap();
        fs::write(fixture.path().join("file�"), b"\xff").unwrap();
        assert_eq!(provider.read_native_text(native).unwrap(), "text");
        assert!(matches!(
            provider.read_bounded(native, ReadRequest::Bytes(4)),
            Ok(ReadOutput::Bytes(bytes)) if bytes == b"text"
        ));
        assert!(matches!(
            provider.read_bounded(native, ReadRequest::Text(3)),
            Err(ProviderError::Modeled(IoError::LimitExceeded))
        ));
        assert!(matches!(
            provider.read_text("file�"),
            Err(ProviderError::Modeled(IoError::InvalidUtf8(0)))
        ));
        assert_denied(provider.read_native_text(OsStr::from_bytes(b"../file\xff")));
        assert_denied(
            provider.read_bounded(OsStr::from_bytes(b"../file\xff"), ReadRequest::Bytes(4)),
        );
    }

    #[test]
    fn ordered_text_access_stays_on_the_authorized_handle() {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path().join("root");
        fs::create_dir_all(root.join("nested")).unwrap();
        fs::write(root.join("nested/data"), "old").unwrap();
        let mut provider = provider(&root);
        let original = fixture.path().join("original");
        fs::rename(&root, &original).unwrap();
        fs::create_dir_all(root.join("nested")).unwrap();
        fs::write(root.join("nested/data"), "replacement root").unwrap();

        let linked = linked(
            fixture.path(),
            r#"use std.fs (readText, writeText)
main(path) : String → String
  ←
    before ← readText(path)
    _ ← writeText(path, "new")
    before
"#,
        );
        let plan = linked.ordered_plan().unwrap().unwrap();
        let grants = EffectGrants::default()
            .read("nested/data")
            .write("nested/data");
        let mut bindings = EffectBindings::new(&mut provider, &grants, &grants, &grants);
        assert_eq!(
            plan.run(r#"["nested/data"]"#, false, &mut bindings)
                .unwrap()
                .0,
            r#"⟨result: "old"⟩"#
        );
        assert_eq!(
            fs::read_to_string(original.join("nested/data")).unwrap(),
            "new"
        );
        assert_eq!(
            fs::read_to_string(root.join("nested/data")).unwrap(),
            "replacement root"
        );

        assert!(matches!(
            provider.read_text("nested/new"),
            Err(ProviderError::Modeled(IoError::NotFound))
        ));
        provider.write_text("nested/new", "created").unwrap();
        assert_eq!(
            fs::read_to_string(original.join("nested/new")).unwrap(),
            "created"
        );
        assert!(!root.join("nested/new").exists());
    }

    #[test]
    fn text_access_rejects_aliases_links_and_special_files() {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path().join("root");
        fs::create_dir(&root).unwrap();
        let mut provider = provider(&root);
        let outside = fixture.path().join("outside");
        fs::create_dir(&outside).unwrap();
        fs::write(outside.join("data"), "outside").unwrap();
        symlink(&outside, root.join("directory-link")).unwrap();
        symlink("../outside/data", root.join("file-link")).unwrap();
        fs::write(root.join("local"), "inside").unwrap();
        symlink("local", root.join("in-scope-link")).unwrap();
        fs::hard_link(outside.join("data"), root.join("hard-link")).unwrap();
        mknodat(
            CWD,
            root.join("fifo"),
            FileType::Fifo,
            Mode::RUSR | Mode::WUSR,
            0,
        )
        .unwrap();

        for name in [
            "",
            ".",
            "../outside/data",
            "./local",
            "local/",
            "directory-link//data",
            "directory-link/../local",
            "directory-link/data",
            "file-link",
            "in-scope-link",
            "hard-link",
            "fifo",
            "local\0ignored",
            outside.join("data").to_str().unwrap(),
        ] {
            assert_denied(provider.read_text(name));
            assert_denied(provider.write_text(name, "changed"));
        }
        assert_eq!(fs::read_to_string(root.join("local")).unwrap(), "inside");
        assert_eq!(fs::read_to_string(outside.join("data")).unwrap(), "outside");
    }

    #[test]
    fn concurrent_replacement_cannot_redirect_text_access() {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path().join("root");
        fs::create_dir_all(root.join("nested")).unwrap();
        let mut provider = provider(&root);
        let outside = fixture.path().join("outside");
        fs::create_dir(&outside).unwrap();
        fs::write(outside.join("data"), "outside").unwrap();
        fs::write(root.join("nested/data"), "inside").unwrap();
        let nested = root.join("nested");
        let exchange = root.join("exchange");
        symlink(&outside, &exchange).unwrap();

        let start = Barrier::new(2);
        thread::scope(|scope| {
            scope.spawn(|| {
                start.wait();
                for _ in 0..1000 {
                    renameat_with(CWD, &nested, CWD, &exchange, RenameFlags::EXCHANGE).unwrap();
                    thread::yield_now();
                }
            });
            start.wait();
            for _ in 0..1000 {
                match provider.read_text("nested/data") {
                    Ok(text) => assert_eq!(text, "inside"),
                    result => assert_denied(result),
                }
                // Unavailable if the name changed at every try, before Linux 7.2.
                match provider.write_text("nested/data", "inside") {
                    Ok(()) | Err(ProviderError::Modeled(IoError::Unavailable)) => {}
                    result => assert_denied(result),
                }
            }
        });
        assert_eq!(fs::read_to_string(outside.join("data")).unwrap(), "outside");
        assert_eq!(provider.read_text("nested/data").unwrap(), "inside");
    }

    #[test]
    fn os_rename_is_anchored_and_operates_on_entries_without_following_links() {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path().join("root");
        fs::create_dir_all(root.join("nested")).unwrap();
        let mut provider = provider(&root);
        fs::write(root.join("source"), "new").unwrap();
        let outside = fixture.path().join("outside");
        fs::write(&outside, "outside").unwrap();
        symlink(&outside, root.join("destination")).unwrap();

        assert_denied(provider.rename("source", "nested/moved"));
        assert_denied(provider.rename("nested/data", "destination"));
        assert_denied(provider.rename("source", "../outside"));
        let linked = linked(fixture.path(), RENAME);
        let plan = linked.ordered_plan().unwrap().unwrap();
        let grants = EffectGrants::default().write("source").write("destination");
        let mut bindings = EffectBindings::new(&mut provider, &grants, &grants, &grants);
        assert_eq!(
            plan.run(RENAME_INPUT, false, &mut bindings).unwrap().0,
            "⟨result: Ok(())⟩"
        );
        assert!(!root.join("source").exists());
        assert_eq!(fs::read_to_string(root.join("destination")).unwrap(), "new");
        assert_eq!(fs::read_to_string(&outside).unwrap(), "outside");

        symlink(&outside, root.join("source")).unwrap();
        provider.rename("source", "destination").unwrap();
        assert_eq!(fs::read_link(root.join("destination")).unwrap(), outside);
        assert_denied(provider.read_text("destination"));
    }

    /// Every other test here, on the way for kernels before 7.2.
    #[test]
    fn older_kernels_pass_the_same_tests() {
        let fixture = tempfile::tempdir().unwrap();
        let older = OlderKernel::new(fixture.path());
        // An open that waits for the other end of a FIFO must fail, not hang.
        let output = older
            .command("timeout")
            .arg("60")
            .arg(std::env::current_exe().unwrap())
            .args(["linux::", "--skip", "older_kernels"])
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&output.stdout);
        assert!(output.status.success(), "{text}");
        assert!(text.contains(" 9 passed; 0 failed"), "{text}");
    }

    /// Move or exchange the directory of a file just before each lookup.
    #[test]
    fn older_kernels_never_write_below_a_moved_directory() {
        let fixture = tempfile::tempdir().unwrap();
        let older = OlderKernel::new(fixture.path());
        let source = fixture.path().join("write.tes");
        fs::write(
            &source,
            "use std.fs (writeText)\nmain(name) : String → Unit ← writeText(name, \"new\")\n",
        )
        .unwrap();
        // The calls of openat2 before the first lookup of the name are the
        // two checks of the root.
        let run = |call: usize, inside: &str, outside: Option<&str>| {
            let base = tempfile::tempdir_in(fixture.path()).unwrap();
            let [root, other] = ["root", "other"].map(|name| base.path().join(name));
            fs::create_dir_all(root.join("sub")).unwrap();
            if !inside.is_empty() {
                fs::write(root.join("sub/file"), inside).unwrap();
            }
            if let Some(text) = outside {
                fs::create_dir(&other).unwrap();
                fs::write(other.join("file"), text).unwrap();
            }
            let log = base.path().join("log");
            let mut command = older.moving(call, &root.join("sub"), &other, "/usr/bin/strace");
            command
                .args(["-f", "-qq", "-e", "trace=openat2", "-o"])
                .arg(&log);
            command
                .arg(env!("CARGO_BIN_EXE_tessera"))
                .arg("run")
                .arg(&source);
            command.arg(format!("--fs-root={}", root.display()));
            command.arg("--write=sub/file").stdin(Stdio::piped());
            command.stdout(Stdio::piped()).stderr(Stdio::piped());
            let mut child = command.spawn().unwrap();
            let mut input = child.stdin.take().unwrap();
            input.write_all(b"[\"sub/file\"]").unwrap();
            drop(input);
            let output = child.wait_with_output().unwrap();
            let log = fs::read_to_string(&log).expect("this test requires strace");
            let calls = log.matches("openat2(").count();
            let read = |path: &Path| fs::read_to_string(path.join("file")).unwrap_or_default();
            let error = String::from_utf8(output.stderr).unwrap();
            (calls, error, read(&root.join("sub")), read(&other))
        };
        // Moved away: refused, and nothing is written to where it is now.
        for (inside, lookups) in [("old", 3), ("", 4)] {
            for call in 3..3 + lookups {
                let (_, error, _, moved) = run(call, inside, None);
                assert!(error.contains("writeText: NotFound"), "{call}: {error}");
                assert_eq!(moved, inside, "moved before call {call}");
            }
            // The program has no later lookup.
            let (calls, error, written, moved) = run(3 + lookups, inside, None);
            assert_eq!((calls, error.as_str()), (2 + lookups, ""));
            assert_eq!((written.as_str(), moved.as_str()), ("new", ""));
        }
        // Exchanged before the last lookup: the file is not the one that the
        // directory was asked about, so it starts again.
        let (calls, error, written, moved) = run(5, "old", Some("other"));
        assert_eq!((calls, error.as_str()), (2 + 3 + 3, ""));
        assert_eq!((written.as_str(), moved.as_str()), ("new", "old"));
    }

    /// Another program creates the file after the lookups and before the create.
    #[test]
    fn older_kernels_open_a_file_that_appears_before_its_creation() {
        let fixture = tempfile::tempdir().unwrap();
        let older = OlderKernel::new(fixture.path());
        let source = fixture.path().join("write.tes");
        fs::write(
            &source,
            "use std.fs (writeText)\nmain() : () → Unit ← writeText(\"file\", \"new\")\n",
        )
        .unwrap();
        let root = fixture.path().join("root");
        fs::create_dir(&root).unwrap();
        let staged = fixture.path().join("staged");
        fs::write(&staged, "from another program").unwrap();
        // Two checks of the root and three lookups come before the create.
        let output = older
            .moving(
                6,
                &staged,
                &root.join("file"),
                env!("CARGO_BIN_EXE_tessera"),
            )
            .arg("run")
            .arg(&source)
            .arg(format!("--fs-root={}", root.display()))
            .arg("--write=file")
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert!(!staged.exists());
        assert_eq!(fs::read_to_string(root.join("file")).unwrap(), "new");
    }

    /// Ends the other thread of a race, also when the test fails.
    struct Set<'a>(&'a AtomicBool);

    impl Drop for Set<'_> {
        fn drop(&mut self) {
            self.0.store(true, SeqCst);
        }
    }

    fn fifo(path: &Path) {
        mknodat(CWD, path, FileType::Fifo, Mode::RUSR | Mode::WUSR, 0).unwrap();
    }

    #[test]
    fn each_kind_of_file_has_the_same_result_on_every_kernel() {
        use IoError::{Denied, NotFound, Unavailable};
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path();
        for directory in ["sub", "shut", "fixed"] {
            fs::create_dir(root.join(directory)).unwrap();
            fs::write(root.join(directory).join("file"), "old").unwrap();
        }
        for (name, mode) in [
            ("file", 0o600),
            ("no-access", 0),
            ("read-only", 0o400),
            ("write-only", 0o200),
        ] {
            fs::write(root.join(name), "old").unwrap();
            fs::set_permissions(root.join(name), fs::Permissions::from_mode(mode)).unwrap();
        }
        for (name, mode) in [("shut", 0), ("fixed", 0o500)] {
            fs::set_permissions(root.join(name), fs::Permissions::from_mode(mode)).unwrap();
        }
        symlink("nowhere", root.join("dangling")).unwrap();
        symlink("sub", root.join("sub-link")).unwrap();
        let _socket = UnixListener::bind(root.join("socket")).unwrap();
        fs::copy("/usr/bin/sleep", root.join("running")).unwrap();
        let mut running = Command::new(root.join("running"))
            .arg("60")
            .spawn()
            .unwrap();
        let long = "x".repeat(300);

        let mut files = provider(root);
        for (name, read, write) in [
            ("file", None, None),
            ("sub/file", None, None),
            ("fixed/file", None, None),
            ("no-access", Some(Denied), Some(Denied)),
            ("read-only", None, Some(Denied)),
            ("write-only", Some(Denied), None),
            ("shut/file", Some(Denied), Some(Denied)),
            ("absent", Some(NotFound), None),
            ("sub/absent", Some(NotFound), None),
            ("fixed/absent", Some(NotFound), Some(Denied)),
            ("none/absent", Some(NotFound), Some(NotFound)),
            ("file/absent", Some(Denied), Some(Denied)),
            ("sub", Some(Denied), Some(Denied)),
            ("shut", Some(Denied), Some(Denied)),
            ("socket", Some(Denied), Some(Denied)),
            ("dangling", Some(Denied), Some(Denied)),
            ("sub-link/file", Some(Denied), Some(Denied)),
            ("sub-link/absent", Some(Denied), Some(Denied)),
            // ETXTBSY and ENAMETOOLONG.
            ("running", Some(IoError::InvalidUtf8(24)), Some(Unavailable)),
            (long.as_str(), Some(Unavailable), Some(Unavailable)),
        ] {
            let error = |result: Result<(), ProviderError>| match result {
                Ok(()) => None,
                Err(ProviderError::Modeled(error)) => Some(error),
                Err(error) => panic!("{name}: {error:?}"),
            };
            let found = error(files.read_text(name).map(|text| assert_eq!(text, "old")));
            if name == "running" {
                assert!(found.is_some());
            } else {
                assert_eq!(found, read, "read {name}");
            }
            assert_eq!(error(files.write_text(name, "new")), write, "write {name}");
        }
        assert!(!root.join("nowhere").exists());
        running.kill().unwrap();
        running.wait().unwrap();
        // So that the directory of the test can be removed.
        for name in ["shut", "fixed"] {
            fs::set_permissions(root.join(name), fs::Permissions::from_mode(0o700)).unwrap();
        }

        // Devices, and other mounts.
        let mut devices = provider(Path::new("/dev"));
        for name in ["null", "zero", "tty", "shm"] {
            assert_denied(devices.read_text(name));
            assert_denied(devices.write_text(name, ""));
        }
        assert_denied(provider(Path::new("/")).read_text("proc/version"));
    }

    #[test]
    fn a_swapped_name_never_opens_another_kind_of_file() {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path();
        for name in ["name", "other", "outside"] {
            fs::write(root.join(name), name).unwrap();
        }
        fifo(&root.join("fifo"));
        fs::create_dir(root.join("directory")).unwrap();
        symlink("outside", root.join("link")).unwrap();
        let mut provider = provider(root);
        let done = AtomicBool::new(false);
        let (mut names, mut others, mut refused) = (0, 0, 0);
        thread::scope(|scope| {
            scope.spawn(|| {
                let name = root.join("name");
                while !done.load(SeqCst) {
                    for other in ["other", "fifo", "directory", "link"] {
                        for _ in 0..2 {
                            let other = root.join(other);
                            renameat_with(CWD, &name, CWD, other, RenameFlags::EXCHANGE).unwrap();
                        }
                    }
                }
            });
            let _end = Set(&done);
            // An opened FIFO would block here. Go on until each result was seen.
            let mut rounds = 0;
            while rounds < 20_000 || names == 0 || others == 0 || refused == 0 {
                rounds += 1;
                assert!(rounds < 20_000_000, "{names} {others} {refused}");
                match provider.read_text("name") {
                    Ok(text) if text == "name" => names += 1,
                    Ok(text) if text == "other" => others += 1,
                    Ok(text) => panic!("{text}"),
                    result => {
                        assert_denied(result);
                        refused += 1;
                    }
                }
            }
        });
    }

    #[test]
    fn a_name_that_comes_and_goes_is_created_or_opened() {
        let fixture = tempfile::tempdir().unwrap();
        let path = fixture.path().join("name");
        let mut provider = provider(fixture.path());
        let done = AtomicBool::new(false);
        let mut written = 0;
        thread::scope(|scope| {
            scope.spawn(|| {
                while !done.load(SeqCst) {
                    File::create_new(&path).ok();
                    fs::remove_file(&path).ok();
                }
            });
            let _end = Set(&done);
            for _ in 0..20_000 {
                match provider.write_text("name", "text") {
                    Ok(()) => written += 1,
                    // Removed between the open and the check of its links.
                    Err(ProviderError::Modeled(IoError::Denied)) => {}
                    // Gone and back at every try. How often depends on the machine:
                    // in a virtual one both loops can fall into step.
                    Err(ProviderError::Modeled(IoError::Unavailable)) => {}
                    Err(error) => panic!("{error:?}"),
                }
            }
        });
        assert!(written > 0);
    }

    #[test]
    fn a_refused_fifo_leaves_its_writer_waiting() {
        let fixture = tempfile::tempdir().unwrap();
        let path = fixture.path().join("fifo");
        fifo(&path);
        let mut provider = provider(fixture.path());
        let woken = AtomicBool::new(false);
        thread::scope(|scope| {
            scope.spawn(|| {
                File::options().write(true).open(&path).unwrap();
                woken.store(true, SeqCst);
            });
            thread::sleep(Duration::from_millis(100));
            assert_denied(provider.read_text("fifo"));
            assert_denied(provider.write_text("fifo", "text"));
            thread::sleep(Duration::from_millis(100));
            let early = woken.load(SeqCst);
            File::open(&path).unwrap();
            assert!(!early, "the writer was woken");
        });
    }
}
