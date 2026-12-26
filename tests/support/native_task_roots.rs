// Compiled only by native_build's unit-test probe, inside `scalar`.
use std::sync::{Arc as ProbeArc, mpsc as probe_mpsc};

thread_local! {
    static PROBE_LOAN: std::cell::OnceCell<(probe_mpsc::Sender<()>, probe_mpsc::Receiver<()>)> =
        const { std::cell::OnceCell::new() };
}

// The unit-test host calls this from the UTF-8 helper after obtaining its
// borrowed text, while the emitted kernel's call is still on the worker stack.
pub(crate) fn hold_probe_loan() {
    PROBE_LOAN.with(|loan| {
        if let Some((entered, release)) = loan.get() {
            if entered.send(()).is_ok() {
                let _ = release.recv();
            }
        }
    });
}

pub(super) fn verify_task_roots() -> std::process::ExitCode {
    crate::modules::main(
        &[],
        false,
        |_| Ok(()),
        |binding| {
            let ((), _) = native_tasks::run(binding, vec![], false, |host| async move {
                let site = Site::new("task owner test");
                host.scope(site, async {
                    let fifo = host.channel(&Scalar::Int(1), site)?;
                    let sender = fifo.field(0).clone();
                    let receiver = fifo.field(1);
                    let queued: ProbeArc<str> = "queued".into();
                    let parked: ProbeArc<str> = "é😀".into();
                    let queued_root = ProbeArc::downgrade(&queued);
                    let parked_root = ProbeArc::downgrade(&parked);

                    let child_host = host.clone();
                    let child =
                        host.spawn(&Scalar::Seq([].into()), &[], false, site, async move {
                            child_host
                                .exchange(&sender, Some(Scalar::String(queued.into())), site)
                                .await?;
                            child_host
                                .exchange(&sender, Some(Scalar::String(parked.into())), site)
                                .await
                        })?;
                    host.yield_now(site).await?;
                    assert_eq!(queued_root.strong_count(), 1);
                    assert_eq!(parked_root.strong_count(), 1);

                    std::thread::scope(|workers| {
                        let (entered, observed) = probe_mpsc::channel();
                        let mut releases = Vec::new();
                        let mut joins = Vec::new();
                        for _ in 0..2 {
                            let text = parked_root.upgrade().unwrap();
                            let entered = entered.clone();
                            let (release, resume) = probe_mpsc::channel();
                            releases.push(release);
                            joins.push(workers.spawn(move || {
                                assert!(
                                    PROBE_LOAN.with(|loan| loan.set((entered, resume)).is_ok())
                                );
                                let args = [text.as_ptr() as u64, text.len() as u64];
                                let mut value = 0;
                                let mut failure = [0; 3];
                                // Each worker holds its own Arc, and only the
                                // read-only text loan enters the kernel.
                                let status = unsafe {
                                    PROBE_LENGTH_KERNEL(
                                        args.as_ptr(),
                                        &mut value,
                                        failure.as_mut_ptr(),
                                    )
                                };
                                drop(text);
                                (status, value)
                            }));
                        }
                        drop(entered);
                        for _ in &joins {
                            observed
                                .recv_timeout(std::time::Duration::from_secs(10))
                                .unwrap();
                        }
                        assert_eq!(parked_root.strong_count(), 3);
                        host.cancel(&child, site)?;
                        assert_eq!(parked_root.strong_count(), 2);
                        assert_eq!(queued_root.strong_count(), 1);
                        assert!(matches!(host.join(&child, site)?, Scalar::Option(None)));
                        host.close_channel(receiver, false, site)?;
                        assert_eq!(queued_root.strong_count(), 0);

                        // Also unblocks the workers on error or panic before
                        // scoped threading joins them.
                        drop(releases);
                        for worker in joins {
                            assert_eq!(worker.join().unwrap(), (0, 2));
                        }
                        Ok::<_, NativeFailure>(())
                    })?;
                    assert_eq!(parked_root.strong_count(), 0);
                    assert_eq!(queued_root.strong_count(), 0);
                    Ok(Scalar::Unit)
                })?;
                Ok(())
            })?;
            Ok("task and worker roots released".into())
        },
    )
}
