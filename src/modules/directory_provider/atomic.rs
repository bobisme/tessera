use super::directory_provider::{DirectoryProvider, ReplaceError, ReplaceStage, linux};
use crate::modules::write_all;
use std::{
    ffi::{CStr, CString, OsStr},
    fs::File,
    io::{self, Write},
    os::fd::AsRawFd,
    os::unix::ffi::OsStrExt,
};

// Reserve a prefix for staging entries; the provider rejects them as user keys.
pub(super) const TEMP_PREFIX: &str = ".7317-";
const FS_CASEFOLD_FL: libc::c_int = 0x4000_0000;

pub(super) fn reserved(name: &[u8]) -> bool {
    name.split(|byte| *byte == b'/')
        .any(|part| part.starts_with(TEMP_PREFIX.as_bytes()))
}

pub(super) fn enable(provider: &mut DirectoryProvider) -> io::Result<()> {
    // Linux local ext-family filesystems (including ext4), XFS and Btrfs.
    // Remote, stacked, in-memory and unknown filesystems are not supported.
    let fd = provider.root.as_raw_fd();
    // SAFETY: statfs is a C record of numeric fields. Zeroing also initializes
    // any bytes outside the fields returned by fstatfs in the standalone ABI.
    let mut stat = unsafe { std::mem::zeroed::<libc::statfs>() };
    // SAFETY: the writable statfs record and borrowed fd live across the call.
    if unsafe { libc::fstatfs(fd, &mut stat) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let filesystem = stat.f_type as u32;
    if !matches!(filesystem, 0xef53 | 0x58465342 | 0x9123683e) {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "durable replacement requires ext, XFS or Btrfs",
        ));
    }
    // Linux returns the directory's inode flags in an int. Casefolding can
    // create alternate spellings of both granted keys and reserved names.
    let mut flags: libc::c_int = 0;
    // SAFETY: the directory fd is borrowed and GETFLAGS writes an int.
    if unsafe { libc::ioctl(provider.root.as_raw_fd(), libc::FS_IOC_GETFLAGS, &mut flags) } < 0 {
        return Err(io::Error::last_os_error());
    }
    if flags & FS_CASEFOLD_FL != 0 {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "durable replacement requires a case-sensitive directory",
        ));
    }
    provider.root.sync_all()?;
    provider.atomic_enabled = true;
    Ok(())
}

pub(super) fn replace(
    provider: &DirectoryProvider,
    name: &OsStr,
    bytes: &[u8],
) -> Result<(), ReplaceError> {
    use ReplaceStage::Prepare;
    if !provider.atomic_enabled {
        return Err(before(Prepare, io::ErrorKind::Unsupported.into()));
    }
    let path = provider
        .path(name)
        .ok()
        .filter(|_| !name.as_bytes().contains(&b'/'))
        .ok_or_else(|| before(Prepare, io::ErrorKind::PermissionDenied.into()))?;
    let mut nonce = [0; 16];
    // SAFETY: getrandom receives the writable nonce buffer. An interruption
    // or a short result fails before a staging entry can be created.
    let length =
        unsafe { libc::syscall(libc::SYS_getrandom, nonce.as_mut_ptr(), nonce.len(), 0u32) };
    if length != nonce.len() as libc::c_long {
        return Err(before(
            Prepare,
            if length < 0 {
                io::Error::last_os_error()
            } else {
                io::ErrorKind::UnexpectedEof.into()
            },
        ));
    }
    let nonce = u128::from_ne_bytes(nonce);
    let temp = CString::new(format!("{TEMP_PREFIX}{nonce:032x}")).expect("hex temp name");
    replace_entry(&provider.root, &path, &temp, bytes, |_| Ok(()))
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Step {
    BeforeRename(ReplaceStage),
    Cleanup,
    SyncDirectory,
}

fn before(stage: ReplaceStage, source: io::Error) -> ReplaceError {
    ReplaceError::BeforeRename {
        stage,
        source,
        close_error: None,
        cleanup_error: None,
    }
}

fn replace_entry(
    root: &File,
    destination: &CStr,
    temporary: &CStr,
    bytes: &[u8],
    mut check: impl FnMut(Step) -> io::Result<()>,
) -> Result<(), ReplaceError> {
    use ReplaceStage::{Close, CreateTemporary, Flush, Rename, SyncFile, Write};
    check(Step::BeforeRename(CreateTemporary)).map_err(|error| before(CreateTemporary, error))?;
    let mut file = linux::open_regular(
        root,
        temporary,
        libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL,
    )
    .map_err(|error| before(CreateTemporary, error))?;
    let mut run = |stage, operation: &mut dyn FnMut() -> io::Result<()>| {
        check(Step::BeforeRename(stage))
            .and_then(|()| operation())
            .map_err(|error| (stage, error))
    };

    let staged = run(Write, &mut || {
        write_all(&mut file, bytes).map_err(|error| io::Error::new(error.source.kind(), error))
    })
    .and_then(|()| run(Flush, &mut || file.flush()))
    .and_then(|()| run(SyncFile, &mut || file.sync_all()));
    // Even a failed write or sync must close the acquired descriptor once.
    let closed = linux::close(file).and_then(|()| check(Step::BeforeRename(Close)));
    let installed = match (staged, closed) {
        (Err((stage, error)), closed) => Err((stage, error, closed.err())),
        (Ok(()), Err(error)) => Err((Close, error, None)),
        (Ok(()), Ok(())) => check(Step::BeforeRename(Rename))
            .and_then(|()| linux::rename(root, temporary, destination))
            .map_err(|error| (Rename, error, None)),
    };
    if let Err((stage, source, close_error)) = installed {
        let cleanup_error = check(Step::Cleanup)
            .and_then(|()| {
                // SAFETY: the descriptor is borrowed and the name is NUL-terminated.
                if unsafe { libc::unlinkat(root.as_raw_fd(), temporary.as_ptr(), 0) } == 0 {
                    Ok(())
                } else {
                    Err(io::Error::last_os_error())
                }
            })
            .err();
        // POSIX excludes EIO from the guarantee that a failed rename leaves
        // the destination alone. The staging name can still be cleaned up.
        if stage == Rename && source.raw_os_error() == Some(libc::EIO) {
            return Err(ReplaceError::RenameOutcomeUnknown {
                source,
                cleanup_error,
            });
        }
        return Err(ReplaceError::BeforeRename {
            stage,
            source,
            close_error,
            cleanup_error,
        });
    }

    // Rename consumed the temporary entry. A failed directory sync cannot
    // justify either retrying the rename or removing the installed file.
    check(Step::SyncDirectory)
        .and_then(|()| root.sync_all())
        .map_err(ReplaceError::CommitDurabilityUnknown)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modules::{IoError, ProviderError};
    use ReplaceStage::{Close, CreateTemporary, Flush, Rename, SyncFile, Write};
    use Step::{BeforeRename, Cleanup, SyncDirectory};
    use std::{fs, path::Path, process::Command};

    const STAGES: [ReplaceStage; 6] = [CreateTemporary, Write, Flush, SyncFile, Close, Rename];
    const DESTINATION: &CStr = c"checkpoint";
    const TEMPORARY: &CStr = c".7317-test";
    const NEW: &[u8] = b"\x00new\xff";

    fn fixture() -> (tempfile::TempDir, Option<File>) {
        let directory = tempfile::tempdir().unwrap();
        fs::write(directory.path().join("checkpoint"), b"old").unwrap();
        let root = File::open(directory.path()).unwrap();
        match DirectoryProvider::new(root).and_then(DirectoryProvider::with_atomic_replacement) {
            Ok(provider) => (directory, Some(provider.root)),
            Err(error) if error.kind() == io::ErrorKind::Unsupported => {
                eprintln!("atomic replacement unavailable: {error}");
                (directory, None)
            }
            Err(error) => panic!("could not prepare atomic replacement fixture: {error}"),
        }
    }

    fn restarted_read(path: &Path) -> Vec<u8> {
        let read = Command::new("cat")
            .arg(path.join("checkpoint"))
            .output()
            .unwrap();
        assert!(read.status.success());
        read.stdout
    }

    #[test]
    fn replacement_failures_before_rename_keep_the_old_file_and_cleanup() {
        for failed in STAGES {
            let (directory, Some(root)) = fixture() else {
                return;
            };
            let mut steps = Vec::new();
            let error = replace_entry(&root, DESTINATION, TEMPORARY, NEW, |step| {
                steps.push(step);
                if step == BeforeRename(failed) {
                    Err(io::Error::other("injected failure"))
                } else {
                    Ok(())
                }
            })
            .unwrap_err();
            assert!(matches!(
                error,
                ReplaceError::BeforeRename { stage, close_error: None, cleanup_error: None, .. }
                    if failed == stage
            ));
            let mut expected: Vec<_> = STAGES
                .into_iter()
                .take_while(|stage| *stage != failed)
                .chain([failed])
                .map(BeforeRename)
                .collect();
            if matches!(failed, Write | Flush | SyncFile) {
                expected.push(BeforeRename(Close));
            }
            if failed != CreateTemporary {
                expected.push(Cleanup);
            }
            assert_eq!(steps, expected);
            assert_eq!(restarted_read(directory.path()), b"old");
            assert!(!directory.path().join(".7317-test").exists());
        }
    }

    #[test]
    fn close_and_cleanup_errors_are_secondary_to_a_failed_write() {
        let (directory, Some(root)) = fixture() else {
            return;
        };
        let error = replace_entry(&root, DESTINATION, TEMPORARY, NEW, |step| match step {
            BeforeRename(Write) => Err(io::Error::from_raw_os_error(libc::ENOSPC)),
            BeforeRename(Close) => Err(io::Error::other("close")),
            Cleanup => Err(io::Error::other("cleanup")),
            _ => Ok(()),
        })
        .unwrap_err();
        let ReplaceError::BeforeRename {
            stage: Write,
            source,
            close_error: Some(close),
            cleanup_error: Some(cleanup),
        } = &error
        else {
            panic!("{error:?}")
        };
        assert_eq!(source.raw_os_error(), Some(libc::ENOSPC));
        assert_eq!(close.to_string(), "close");
        assert_eq!(cleanup.to_string(), "cleanup");
        assert!(matches!(
            linux::modeled_replace(error),
            ProviderError::Modeled(IoError::DiskFull)
        ));
        assert_eq!(restarted_read(directory.path()), b"old");
        assert!(directory.path().join(".7317-test").exists());
    }

    #[test]
    fn directory_sync_failure_reports_uncertainty_without_undoing_rename() {
        for sync_fails in [false, true] {
            let (directory, Some(root)) = fixture() else {
                return;
            };
            let mut steps = Vec::new();
            let result = replace_entry(&root, DESTINATION, TEMPORARY, NEW, |step| {
                steps.push(step);
                if step == SyncDirectory && sync_fails {
                    Err(io::Error::other("directory sync"))
                } else {
                    Ok(())
                }
            });
            if sync_fails {
                assert!(matches!(
                    result,
                    Err(ReplaceError::CommitDurabilityUnknown(_))
                ));
            } else {
                result.unwrap();
            }
            assert_eq!(
                steps,
                STAGES
                    .into_iter()
                    .map(BeforeRename)
                    .chain([SyncDirectory])
                    .collect::<Vec<_>>()
            );
            assert_eq!(restarted_read(directory.path()), NEW);
            assert!(!directory.path().join(".7317-test").exists());
        }
    }

    #[test]
    fn rename_io_error_is_ambiguous_even_with_a_successful_cleanup() {
        let (directory, Some(root)) = fixture() else {
            return;
        };
        let error = replace_entry(&root, DESTINATION, TEMPORARY, NEW, |step| {
            if step == BeforeRename(Rename) {
                Err(io::Error::from_raw_os_error(libc::EIO))
            } else {
                Ok(())
            }
        })
        .unwrap_err();
        assert!(matches!(
            error,
            ReplaceError::RenameOutcomeUnknown {
                cleanup_error: None,
                ..
            }
        ));
        assert_eq!(restarted_read(directory.path()), b"old");
        assert!(!directory.path().join(".7317-test").exists());
    }

    #[test]
    fn disk_full_before_rename_is_distinct_from_disk_full_after_rename() {
        for (failed, expected, visible) in [
            (BeforeRename(SyncFile), IoError::DiskFull, b"old".as_slice()),
            (SyncDirectory, IoError::CommitDurabilityUnknown, NEW),
        ] {
            let (directory, Some(root)) = fixture() else {
                return;
            };
            let error = replace_entry(&root, DESTINATION, TEMPORARY, NEW, |step| {
                if step == failed {
                    Err(io::Error::from_raw_os_error(libc::ENOSPC))
                } else {
                    Ok(())
                }
            })
            .unwrap_err();
            assert!(
                matches!(linux::modeled_replace(error), ProviderError::Modeled(error) if error == expected)
            );
            assert_eq!(restarted_read(directory.path()), visible);
            assert!(!directory.path().join(".7317-test").exists());
        }
    }

    #[test]
    fn exclusive_create_preserves_a_colliding_entry_and_rename_error_cleans_up() {
        let (directory, Some(root)) = fixture() else {
            return;
        };
        let collision = directory.path().join(".7317-test");
        fs::write(&collision, b"other writer").unwrap();
        let error = replace_entry(&root, DESTINATION, TEMPORARY, NEW, |_| Ok(())).unwrap_err();
        assert!(
            matches!(error, ReplaceError::BeforeRename { stage: CreateTemporary, source, .. }
            if source.kind() == io::ErrorKind::AlreadyExists)
        );
        assert_eq!(fs::read(&collision).unwrap(), b"other writer");
        assert_eq!(restarted_read(directory.path()), b"old");
        fs::remove_file(&collision).unwrap();

        fs::create_dir(directory.path().join("destination-dir")).unwrap();
        let error =
            replace_entry(&root, c"destination-dir", TEMPORARY, NEW, |_| Ok(())).unwrap_err();
        assert!(matches!(
            error,
            ReplaceError::BeforeRename {
                stage: Rename,
                cleanup_error: None,
                ..
            }
        ));
        assert!(directory.path().join("destination-dir").is_dir());
        assert!(!collision.exists());
    }
}
