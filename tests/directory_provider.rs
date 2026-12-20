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
mod linux {
    use super::*;
    use rustix::fs::{CWD, FileType, Mode, RenameFlags, mknodat, renameat_with};
    use std::{os::unix::fs::symlink, sync::Barrier, thread};
    use tessera::modules::{EffectProvider, IoError, ProviderError};

    fn provider(root: &Path) -> Option<DirectoryProvider> {
        match DirectoryProvider::new(File::open(root).unwrap()) {
            Ok(provider) => Some(provider),
            Err(error) if error.kind() == ErrorKind::Unsupported => {
                eprintln!("directory provider unavailable: {error}");
                None
            }
            Err(error) => panic!("unexpected provider setup error: {error}"),
        }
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
        let Some(mut provider) = provider(fixture.path()) else {
            return;
        };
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
        let Some(mut provider) = provider(&root) else {
            return;
        };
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
        let Some(mut provider) = provider(&root) else {
            return;
        };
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
        let Some(mut provider) = provider(&root) else {
            return;
        };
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
                if let Err(error) = provider.write_text("nested/data", "inside") {
                    assert_denied::<()>(Err(error));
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
        let Some(mut provider) = provider(&root) else {
            return;
        };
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
}
