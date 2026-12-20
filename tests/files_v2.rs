use std::num::NonZeroUsize;

use tessera::modules::{EffectGrants, IoError, OrderedPlan, Project};
use tessera::simulation::files_v2::{
    AtomicRename::{self, PersistsOnDirectorySync, PersistsOnRename, Unsupported},
    Crash::{self, PowerLoss, Restart},
    CrashInjection,
    CrashPoint::{self, *},
    FileError, FilesV2, ReplaceError, ReplaceStage, WriteStep,
};
use tessera::simulation::{
    self, Budgets, Config, FaultRule, Limit, Operation, OperationOutcome, ProviderVersion,
    ReplacementFault, Stop, TaskId, World,
};

const TARGET: &str = "checkpoint";
const TEMPORARY: &str = ".7317-00000000000000000000000000000000";
const OLD: &[u8] = b"previous checkpoint";
const NEW: &[u8] = b"\x00new\xff";
const SHORT_WRITES: &[WriteStep] = &[WriteStep::Limit(1), WriteStep::Limit(2)];

fn fixture(policy: AtomicRename) -> FilesV2 {
    FilesV2::new(policy, [(TARGET.into(), OLD.to_vec())])
}

fn interrupt(files: &mut FilesV2, writes: &[WriteStep], point: CrashPoint, crash: Crash) {
    let injection = CrashInjection { crash, point };
    assert_eq!(
        files.replace_atomic(TARGET, NEW, writes, Some(injection)),
        Err(ReplaceError::Crashed(injection))
    );
}

#[test]
fn every_replacement_boundary_preserves_a_complete_checkpoint() {
    let checkpoints = [
        BeforeCreateTemporary,
        AfterCreateTemporary,
        AfterWrite(1),
        AfterWrite(2),
        AfterWrite(3),
        AfterFlush,
        AfterSyncFile,
        AfterClose,
        AfterRename,
        AfterSyncDirectory,
    ];
    for policy in [PersistsOnDirectorySync, PersistsOnRename] {
        for crash in [Restart, PowerLoss] {
            for point in checkpoints {
                let mut files = fixture(policy);
                interrupt(&mut files, SHORT_WRITES, point, crash);
                let durable = match (point, policy) {
                    (AfterSyncDirectory, _) | (AfterRename, PersistsOnRename) => NEW,
                    _ => OLD,
                };
                let visible = match (point, crash) {
                    (AfterRename | AfterSyncDirectory, Restart) => NEW,
                    _ => durable,
                };
                assert_eq!(
                    files.bytes(TARGET),
                    Some(visible),
                    "{policy:?} {crash:?} {point:?}"
                );
                assert_eq!(
                    files.durable_bytes(TARGET),
                    Some(durable),
                    "{policy:?} {crash:?} {point:?}"
                );
            }
        }

        let mut files = fixture(policy);
        files
            .replace_atomic(TARGET, NEW, SHORT_WRITES, None)
            .unwrap();
        // The completed return is what the external harness acknowledges.
        files.crash(PowerLoss);
        assert_eq!(files.bytes(TARGET), Some(NEW));
        assert_eq!(files.bytes(TEMPORARY), None);
    }
}

#[test]
fn restart_exposes_exact_short_write_prefix_and_leaves_staging_for_recovery() {
    for (attempt, prefix) in [(1, 1), (2, 3), (3, NEW.len())] {
        let mut files = fixture(PersistsOnDirectorySync);
        interrupt(&mut files, SHORT_WRITES, AfterWrite(attempt), Restart);
        assert_eq!(files.bytes(TEMPORARY), Some(&NEW[..prefix]));
        assert_eq!(files.durable_bytes(TEMPORARY), None);
        assert_eq!(files.bytes(TARGET), Some(OLD));
        files.crash(PowerLoss);
        assert_eq!(files.bytes(TEMPORARY), None);
        assert_eq!(files.bytes(TARGET), Some(OLD));
    }
}

#[test]
fn interrupted_writes_retry_at_the_same_offset_and_empty_replacements_skip_writing() {
    let mut files = fixture(PersistsOnDirectorySync);
    let writes = [WriteStep::Limit(1), WriteStep::Interrupted];
    interrupt(&mut files, &writes, AfterWrite(2), Restart);
    assert_eq!(files.bytes(TEMPORARY), Some(&NEW[..1]));

    files.replace_atomic(TARGET, NEW, &writes, None).unwrap();
    assert_eq!(files.durable_bytes(TARGET), Some(NEW));
    files
        .replace_atomic(TARGET, b"", &[WriteStep::DiskFull], None)
        .unwrap();
    assert_eq!(files.durable_bytes(TARGET), Some(&[][..]));
}

#[test]
fn failed_write_closes_and_cleans_up_without_installing_a_prefix() {
    for (step, source) in [
        (WriteStep::Limit(0), FileError::ZeroProgress),
        (WriteStep::DiskFull, FileError::DiskFull),
    ] {
        let writes = [WriteStep::Limit(1), step];
        let mut files = fixture(PersistsOnDirectorySync);
        assert_eq!(
            files.replace_atomic(TARGET, NEW, &writes, None),
            Err(ReplaceError::BeforeRename {
                stage: ReplaceStage::Write,
                source,
            })
        );
        assert_eq!(files.bytes(TEMPORARY), None);
        for crash in [Restart, PowerLoss] {
            for point in [AfterWrite(2), AfterClose, AfterCleanup] {
                let mut files = fixture(PersistsOnDirectorySync);
                interrupt(&mut files, &writes, point, crash);
                assert_eq!(files.bytes(TARGET), Some(OLD));
                let staged = (crash == Restart && point != AfterCleanup).then_some(&NEW[..1]);
                assert_eq!(files.bytes(TEMPORARY), staged);
            }
        }
    }
}

#[test]
fn buffered_visible_and_durable_content_are_independent() {
    let mut files = fixture(PersistsOnDirectorySync);
    let writer = files.open_truncate(TARGET);
    assert_eq!(files.bytes(TARGET), Some(&[][..]));
    assert_eq!(files.durable_bytes(TARGET), Some(OLD));
    assert_eq!(files.write(&writer, NEW, 1), Ok(1));
    assert_eq!(files.buffer_write(&writer, &NEW[1..], usize::MAX), Ok(4));
    assert_eq!(files.bytes(TARGET), Some(&NEW[..1]));
    files.sync_file(&writer).unwrap();
    assert_eq!(files.durable_bytes(TARGET), Some(&NEW[..1]));
    files.crash(Restart);
    assert_eq!(files.flush(&writer), Err(FileError::Closed));
    assert_eq!(files.bytes(TARGET), Some(&NEW[..1]));

    let writer = files.open_truncate(TARGET);
    files.buffer_write(&writer, NEW, usize::MAX).unwrap();
    files.flush(&writer).unwrap();
    assert_eq!(files.bytes(TARGET), Some(NEW));
    files.crash(PowerLoss);
    assert_eq!(files.sync_file(&writer), Err(FileError::Closed));
    assert_eq!(files.bytes(TARGET), Some(&NEW[..1]));
}

#[test]
fn file_and_directory_sync_do_not_substitute_for_each_other() {
    for (sync_file, sync_directory, recovered) in [
        (false, false, None),
        (true, false, None),
        (false, true, Some(&[][..])),
        (true, true, Some(NEW)),
    ] {
        let mut files = fixture(PersistsOnDirectorySync);
        let writer = files.open_truncate("new");
        files.write(&writer, NEW, usize::MAX).unwrap();
        if sync_file {
            files.sync_file(&writer).unwrap();
        }
        if sync_directory {
            files.sync_directory();
        }
        files.crash(PowerLoss);
        assert_eq!(
            files.bytes("new"),
            recovered,
            "{sync_file} {sync_directory}"
        );
    }
}

#[test]
fn rename_keeps_open_handles_on_their_original_file() {
    let mut files = fixture(PersistsOnDirectorySync);
    let old = files.open_truncate(TARGET);
    let new = files.open_truncate("staged");
    files.write(&new, NEW, usize::MAX).unwrap();
    files.sync_file(&new).unwrap();
    files.rename("staged", TARGET).unwrap();
    files.write(&old, b"displaced", usize::MAX).unwrap();
    assert_eq!(files.bytes(TARGET), Some(NEW));
    assert_eq!(files.durable_bytes(TARGET), Some(OLD));
    assert_eq!(files.bytes("staged"), None);
    files.sync_directory();
    files.write(&new, b"visible only", usize::MAX).unwrap();
    files.crash(PowerLoss);
    assert_eq!(files.bytes(TARGET), Some(NEW));
    assert_eq!(files.write(&new, b"stale", 5), Err(FileError::Closed));
    assert_eq!(
        fixture(PersistsOnDirectorySync).close(&old),
        Err(FileError::Closed)
    );
}

#[test]
fn unsupported_rename_and_exclusive_create_leave_existing_names_alone() {
    let mut files = fixture(Unsupported);
    assert_eq!(
        files.replace_atomic(TARGET, NEW, &[], None),
        Err(ReplaceError::BeforeRename {
            stage: ReplaceStage::Prepare,
            source: FileError::AtomicRenameUnsupported,
        })
    );
    assert_eq!(files.bytes(TARGET), Some(OLD));
    assert_eq!(files.bytes(TEMPORARY), None);

    let mut files = FilesV2::new(
        PersistsOnDirectorySync,
        [
            (TARGET.into(), OLD.to_vec()),
            (TEMPORARY.into(), b"collision".to_vec()),
        ],
    );
    assert_eq!(
        files.replace_atomic(TARGET, NEW, &[], None),
        Err(ReplaceError::BeforeRename {
            stage: ReplaceStage::CreateTemporary,
            source: FileError::AlreadyExists,
        })
    );
    assert_eq!(files.bytes(TARGET), Some(OLD));
    assert_eq!(files.bytes(TEMPORARY), Some(b"collision".as_slice()));
    files.replace_atomic(TARGET, NEW, &[], None).unwrap();
    files.crash(PowerLoss);
    assert_eq!(files.bytes(TARGET), Some(NEW));
    assert_eq!(files.bytes(TEMPORARY), Some(b"collision".as_slice()));
}

fn replacement_project() -> (tempfile::TempDir, tessera::modules::Linked) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("replace.tes");
    std::fs::write(
        &path,
        include_str!("fixtures/provider-grants/replace-file.tes"),
    )
    .unwrap();
    let linked = Project::load(&path).unwrap().link().unwrap();
    (dir, linked)
}

fn world(policy: AtomicRename, events: usize) -> World {
    let mut config = Config::new(
        0,
        Budgets {
            fuel: 1000,
            events,
            horizon: 0,
        },
    );
    config
        .providers
        .extend([ProviderVersion::FilesV2, ProviderVersion::ProcessV1]);
    config.atomic_rename = policy;
    config.file_bytes.insert(TARGET.into(), OLD.to_vec());
    World::new(config)
}

fn replace(world: &mut World, plan: &OrderedPlan<'_>) -> simulation::Outcome<String> {
    let grants = EffectGrants::default().write(TARGET);
    world
        .run(
            plan,
            r#"["checkpoint",[0,110,101,119,255]]"#,
            false,
            &grants,
            &grants,
            &grants,
        )
        .map(|(output, _)| output)
}

fn replacement_fault(crash: Option<CrashInjection>, writes: &[WriteStep]) -> ReplacementFault {
    ReplacementFault {
        task: TaskId::ROOT,
        destination: TARGET.into(),
        occurrence: NonZeroUsize::MIN,
        writes: writes.to_vec(),
        crash,
        fail_directory_sync: false,
    }
}

fn assert_returned_error(result: simulation::Outcome<String>, expected: &str) {
    let Err(Stop::Failed(failure)) = result else {
        panic!("expected Err({expected}), got {result:?}");
    };
    assert_eq!(failure.class, tessera::FailureClass::HostOperation);
    assert_eq!(failure.operation.as_deref(), Some("result"));
    assert_eq!(failure.message, format!("entry returned Err({expected})"));
}

#[test]
fn real_replacement_dispatch_recovers_at_each_boundary_without_acknowledging() {
    let (_dir, linked) = replacement_project();
    let plan = simulation::compile(&linked).unwrap();
    for policy in [PersistsOnDirectorySync, PersistsOnRename] {
        for crash in [Restart, PowerLoss] {
            for point in [
                BeforeCreateTemporary,
                AfterCreateTemporary,
                AfterWrite(1),
                AfterWrite(2),
                AfterWrite(3),
                AfterFlush,
                AfterSyncFile,
                AfterClose,
                AfterRename,
                AfterSyncDirectory,
                AfterCleanup,
            ] {
                let mut world = world(policy, 8);
                let injection = CrashInjection { crash, point };
                let writes = if point == AfterCleanup {
                    &[WriteStep::Limit(1), WriteStep::DiskFull]
                } else {
                    SHORT_WRITES
                };
                world
                    .arm_replacement_faults([replacement_fault(Some(injection), writes)])
                    .unwrap();
                assert_eq!(replace(&mut world, &plan), Err(Stop::Crashed(injection)));
                let visible = match (point, crash, policy) {
                    (AfterSyncDirectory, _, _)
                    | (AfterRename, Restart, _)
                    | (AfterRename, PowerLoss, PersistsOnRename) => NEW,
                    _ => OLD,
                };
                assert_eq!(
                    world.file_bytes(TARGET),
                    Some(visible),
                    "{injection:?} {policy:?}"
                );
                assert!(world.acknowledgments().is_empty());
                assert_eq!(world.task(), TaskId(1));
                let [interrupted, recovered] = world.transitions() else {
                    panic!("{:?}", world.transitions());
                };
                assert_eq!(
                    interrupted.operation,
                    Operation::ReplaceFileAtomic(TARGET.into())
                );
                assert_eq!(interrupted.outcome, OperationOutcome::Crashed(injection));
                assert_eq!(interrupted.task, TaskId::ROOT);
                assert_eq!(interrupted.fault, Some(NonZeroUsize::MIN));
                assert_eq!(recovered.task, TaskId(1));
                assert_eq!(
                    recovered.operation,
                    if crash == Restart {
                        Operation::Restart
                    } else {
                        Operation::PowerLoss
                    }
                );

                assert_eq!(replace(&mut world, &plan).unwrap(), "⟨result: Ok(())⟩");
                world.acknowledge("checkpoint", Ok(())).unwrap();
                world.power_loss().unwrap();
                assert_eq!(world.file_bytes(TARGET), Some(NEW));
                assert_eq!(world.acknowledgments()[0].task, TaskId(1));
                assert_eq!(world.acknowledgments()[0].result, Ok(()));
            }
        }
    }
}

#[test]
fn replacement_errors_distinguish_write_failure_from_uncertain_directory_sync() {
    let (_dir, linked) = replacement_project();
    let plan = simulation::compile(&linked).unwrap();
    let mut world = world(PersistsOnDirectorySync, 8);
    for (writes, error, output) in [
        (
            vec![WriteStep::Limit(1), WriteStep::DiskFull],
            IoError::DiskFull,
            "DiskFull",
        ),
        (
            vec![WriteStep::Limit(1), WriteStep::Limit(0)],
            IoError::NoProgress,
            "NoProgress",
        ),
    ] {
        world
            .arm_replacement_faults([replacement_fault(None, &writes)])
            .unwrap();
        assert_returned_error(replace(&mut world, &plan), output);
        assert_eq!(
            world.transitions().last().unwrap().outcome,
            OperationOutcome::IoError(error)
        );
        assert_eq!(world.file_bytes(TARGET), Some(OLD));
        assert_eq!(world.file_bytes(TEMPORARY), None);
    }
    let mut fault = replacement_fault(None, SHORT_WRITES);
    fault.fail_directory_sync = true;
    world.arm_replacement_faults([fault]).unwrap();
    assert_returned_error(replace(&mut world, &plan), "CommitDurabilityUnknown");
    assert_eq!(world.file_bytes(TARGET), Some(NEW));
    assert_eq!(world.durable_file_bytes(TARGET), Some(OLD));
    assert!(world.acknowledgments().is_empty());
    world.power_loss().unwrap();
    assert_eq!(world.file_bytes(TARGET), Some(OLD));
}

#[test]
fn replacement_capability_grants_and_event_budget_preserve_fault_selectors() {
    let (_dir, linked) = replacement_project();
    let plan = simulation::compile(&linked).unwrap();
    let mut unsupported = world(Unsupported, 8);
    assert!(
        matches!(replace(&mut unsupported, &plan), Err(Stop::Failed(failure))
        if failure.class == tessera::FailureClass::MissingProvider)
    );
    assert!(unsupported.transitions().is_empty());

    let allow = EffectGrants::default().write(TARGET);
    let deny = EffectGrants::default();
    let mut candidate = world(PersistsOnDirectorySync, 2);
    let injection = CrashInjection {
        crash: PowerLoss,
        point: AfterWrite(1),
    };
    candidate
        .arm_replacement_faults([replacement_fault(Some(injection), SHORT_WRITES)])
        .unwrap();
    for (operator, package, delegated) in [
        (&deny, &allow, &allow),
        (&allow, &deny, &allow),
        (&allow, &allow, &deny),
    ] {
        let output = candidate
            .run(
                &plan,
                r#"["checkpoint",[1]]"#,
                false,
                operator,
                package,
                delegated,
            )
            .map(|(output, _)| output);
        assert_returned_error(output, "Denied");
    }
    assert!(candidate.transitions().is_empty());
    assert_eq!(
        replace(&mut candidate, &plan),
        Err(Stop::Crashed(injection))
    );
    assert_eq!(candidate.file_bytes(TARGET), Some(OLD));
    assert_eq!(
        replace(&mut candidate, &plan),
        Err(Stop::Inconclusive(Limit::Events { permitted: 2 }))
    );
    assert_eq!(candidate.transitions().len(), 2);
}

#[test]
fn world_handles_publish_buffered_bytes_and_failed_writes_leave_the_offset_unchanged() {
    let mut world = world(PersistsOnDirectorySync, 20);
    let grants = EffectGrants::default().write(TARGET);
    let handle = world.open_truncate(TARGET, [&grants; 3]).unwrap().unwrap();
    world
        .arm_faults([FaultRule {
            task: TaskId::ROOT,
            operation: Operation::WriteHandle(TARGET.into()),
            occurrence: NonZeroUsize::MIN,
            error: IoError::DiskFull,
        }])
        .unwrap();
    assert_eq!(
        world.write_prefix(&handle, NEW, 2).unwrap(),
        Err(IoError::DiskFull)
    );
    assert_eq!(world.file_bytes(TARGET), Some(&[][..]));
    assert_eq!(world.write_prefix(&handle, NEW, 2).unwrap(), Ok(2));
    assert_eq!(world.buffer_write(&handle, &NEW[2..], 10).unwrap(), Ok(3));
    assert_eq!(world.file_bytes(TARGET), Some(&NEW[..2]));
    world.sync_file(&handle).unwrap().unwrap();
    assert_eq!(world.durable_file_bytes(TARGET), Some(&NEW[..2]));
    world.flush_handle(&handle).unwrap().unwrap();
    assert_eq!(world.file_bytes(TARGET), Some(NEW));
    world.restart().unwrap();
    assert_eq!(world.file_bytes(TARGET), Some(NEW));
    assert_eq!(world.close_handle(&handle).unwrap(), Err(IoError::Closed));
    world.sync_directory().unwrap().unwrap();
    world.power_loss().unwrap();
    assert_eq!(world.file_bytes(TARGET), Some(&NEW[..2]));
}

#[test]
fn interrupted_entry_does_not_execute_following_effects_even_after_directory_sync() {
    let linked = Project::load("tests/fixtures/simulation/replace-then-read.tes")
        .unwrap()
        .link()
        .unwrap();
    let plan = simulation::compile(&linked).unwrap();
    let mut world = world(PersistsOnDirectorySync, 10);
    let injection = CrashInjection {
        point: AfterSyncDirectory,
        crash: PowerLoss,
    };
    world
        .arm_replacement_faults([replacement_fault(Some(injection), SHORT_WRITES)])
        .unwrap();
    let grant = EffectGrants::default().write(TARGET).read(TARGET).stdout();
    let run = |world: &mut World| {
        world.run(
            &plan,
            r#"["checkpoint",[0,110,101,119,255]]"#,
            false,
            &grant,
            &grant,
            &grant,
        )
    };
    assert_eq!(run(&mut world), Err(Stop::Crashed(injection)));
    assert_eq!(world.stdout(), "");
    assert_eq!(world.file_bytes(TARGET), Some(NEW));
    assert_eq!(world.transitions().len(), 2);
    assert_eq!(
        run(&mut world).unwrap().0,
        "⟨result: Ok([0, 110, 101, 119, 255])⟩"
    );
    assert_eq!(world.stdout(), "returned\n");
}
