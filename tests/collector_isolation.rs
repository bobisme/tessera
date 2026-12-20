use std::{io, num::NonZeroU32};
use tessera::{
    modules::{EffectBindings, EffectGrants, Project, VirtualProvider},
    observe::{CapturePolicy, Classification, Grant, output::TraceOutput},
    simulation::{self, Budgets, ChoiceStream, Config, ProviderVersion, World},
};

fn policy() -> CapturePolicy {
    use Grant::Metadata;
    CapturePolicy::new(Metadata, Metadata, Metadata, Metadata)
}

#[test]
fn application_reads_exported_history_only_through_ordinary_read_grants() {
    let linked = Project::load("tests/fixtures/simulation/copy.tes")
        .unwrap()
        .link()
        .unwrap();
    let plan = linked.ordered_plan().unwrap().unwrap();
    let mut history = Vec::new();
    let mut capture =
        TraceOutput::bind(policy(), Classification::Public, &mut history, 100).unwrap();
    let mut app = VirtualProvider::default().with_file("history", "private sentinel");
    let grants = EffectGrants::default().stdout().write("copy");
    let read = grants.clone().read("history");
    let run = |app: &mut VirtualProvider, delegated: &EffectGrants| {
        plan.run_entry(
            r#"[true,"history"]"#,
            false,
            &mut EffectBindings::new(app, &read, &read, delegated),
        )
    };
    let denied = capture.run(|| run(&mut app, &grants)).unwrap_err();
    assert_eq!(denied, run(&mut app, &grants).unwrap_err());
    assert_eq!(app.file("copy"), None);
    capture.run(|| run(&mut app, &read)).unwrap();
    assert_eq!(app.file("copy"), Some("private sentinel"));
    assert_eq!(capture.finish().buffered.value, 2);
    assert_eq!(
        String::from_utf8(history).unwrap(),
        "{\"version\":1,\"entry\":\"failed\"}\n{\"version\":1,\"entry\":\"ok\"}\n"
    );
    assert!(
        TraceOutput::bind(
            CapturePolicy::default(),
            Classification::Public,
            io::sink(),
            100
        )
        .is_err()
    );
    assert!(TraceOutput::bind(policy(), Classification::Secret, io::sink(), 100).is_err());
}

#[derive(Default)]
struct Broken(usize);
impl io::Write for Broken {
    fn write(&mut self, _: &[u8]) -> io::Result<usize> {
        self.0 += 1;
        Err(io::ErrorKind::BrokenPipe.into())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn collector_drops_and_failed_drain_leave_virtual_time_choices_and_effects_unchanged() {
    let linked = Project::load("tests/fixtures/simulation/copy.tes")
        .unwrap()
        .link()
        .unwrap();
    let plan = simulation::compile(&linked).unwrap();
    let grants = EffectGrants::default()
        .read("data")
        .write("copy")
        .stdout()
        .random_system();
    let base = || {
        let mut config = Config::new(
            31,
            Budgets {
                fuel: 256,
                events: 8,
                horizon: 60,
            },
        );
        config.providers.extend([
            ProviderVersion::TextFilesV1,
            ProviderVersion::StdoutV1,
            ProviderVersion::RandomSystemV1,
        ]);
        config.files.insert("data".into(), "payload".into());
        World::new(config)
    };
    let run = |w: &mut World| w.run(&plan, r#"[true,"data"]"#, false, &grants, &grants, &grants);
    for capacity in [0, 30, 256] {
        let mut reference = base();
        let mut world = base();
        let mut broken = Broken::default();
        let mut capture =
            TraceOutput::bind(policy(), Classification::Public, &mut broken, capacity).unwrap();
        let n = NonZeroU32::new(37).unwrap();
        for i in 0..50 {
            world.diagnostic_choice(i, n).unwrap();
        }
        assert_eq!(capture.simulate(|| run(&mut world)), run(&mut reference));
        for w in [&mut world, &mut reference] {
            w.schedule_timer(1, 60).unwrap();
        }
        assert_eq!(
            world.advance_to_next_timer().unwrap(),
            reference.advance_to_next_timer().unwrap()
        );
        assert_eq!(
            world.system_seed(&grants, &grants, &grants).unwrap(),
            reference.system_seed(&grants, &grants, &grants).unwrap()
        );
        for stream in [ChoiceStream::Scheduler, ChoiceStream::Faults] {
            assert_eq!(
                world.choose(stream, 7, n).unwrap(),
                reference.choose(stream, 7, n).unwrap()
            );
        }
        let stopped = capture.simulate(|| run(&mut world));
        assert_eq!(stopped, run(&mut reference));
        assert!(matches!(stopped, Err(simulation::Stop::Inconclusive(_))));
        let health = capture.finish();
        assert_eq!(health.sink_failed, capacity != 0);
        assert_eq!(broken.0, usize::from(capacity != 0));
        assert_eq!(
            health.dropped.value,
            match capacity {
                0 => 2,
                30 => 1,
                _ => 0,
            }
        );
        assert_eq!(world.stdout(), "payload\n");
        assert_eq!(world.file("copy"), reference.file("copy"));
        assert_eq!(world.now(), 60);
    }
}
