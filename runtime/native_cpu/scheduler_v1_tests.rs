use super::*;
use std::sync::Barrier;

unsafe fn action(out: *mut u64, words: [u64; 5]) -> u32 {
    unsafe { out.cast::<[u64; 5]>().write(words) };
    0
}

unsafe extern "C" fn send_twice(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
    let [pc, address, _, _, ..] = unsafe { args.cast::<[u64; 7]>().read() };
    let channel = unsafe { (address as *const u64).read_unaligned() };
    unsafe { action(out, [SEND, pc + 1, channel, 0, 0]) }
}

unsafe extern "C" fn finish_send(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
    let [pc, address, len, tag, inbox, inbox_len, _] = unsafe { args.cast::<[u64; 7]>().read() };
    if pc == 2 {
        assert_eq!(tag, SEND_CLOSED);
        assert_eq!(address, inbox);
        assert_eq!(len, inbox_len);
        return unsafe { action(out, [FINISH, len, 0, 0, 0]) };
    }
    unsafe { send_twice(args, out, std::ptr::null_mut()) }
}

fn step(scheduler: &mut Scheduler) -> u32 {
    unsafe { scheduler.step(None, std::ptr::null_mut()) }
}

#[test]
fn parked_send_owns_pending_payload_and_cancel_preserves_committed_queue() {
    for width in [1, 3] {
        let mut scheduler = Scheduler::new(width, 0).unwrap();
        let channel = scheduler.channel(1).unwrap();
        let payload: Payload = channel.to_ne_bytes().as_slice().into();
        let weak = Arc::downgrade(&payload);
        let task = scheduler.spawn(send_twice, 0, payload, 0).unwrap();
        assert_eq!(step(&mut scheduler), OK);
        assert_eq!(weak.strong_count(), 2); // capture + committed message
        assert_eq!(step(&mut scheduler), OK);
        assert_eq!(step(&mut scheduler), BLOCKED);
        assert_eq!(weak.strong_count(), 3); // pending offer owns another edge
        assert_eq!(scheduler.join(task), Err(PENDING));
        scheduler.cancel(task).unwrap();
        assert_eq!(weak.strong_count(), 1);
        assert_eq!(scheduler.join(task), Err(CANCELLED));
        assert_eq!(scheduler.join(task), Err(INVALID));
        scheduler.close(channel, 1).unwrap();
        assert_eq!(weak.strong_count(), 0);
        assert_eq!(step(&mut scheduler), IDLE);
    }
}

#[test]
fn receiver_close_returns_original_owner_and_retries_without_reexecuting_kernel() {
    let mut scheduler = Scheduler::new(1, 0).unwrap();
    let channel = scheduler.channel(1).unwrap();
    let payload: Payload = channel.to_ne_bytes().as_slice().into();
    let weak = Arc::downgrade(&payload);
    let task = scheduler.spawn(finish_send, 0, payload, 0).unwrap();
    assert_eq!(step(&mut scheduler), OK);
    assert_eq!(step(&mut scheduler), OK);
    assert_eq!(step(&mut scheduler), BLOCKED);
    scheduler.close(channel, 1).unwrap();
    assert_eq!(weak.strong_count(), 2);
    assert_eq!(step(&mut scheduler), OK); // retry pending offer; original Arc goes into inbox
    assert_eq!(weak.strong_count(), 2);
    assert_eq!(step(&mut scheduler), OK);
    assert_eq!(weak.strong_count(), 0);
    assert_eq!(scheduler.join(task), Ok(8));
}

static WORKERS: Barrier = Barrier::new(3);

unsafe extern "C" fn parallel_child(args: *const u64, out: *mut u64, failure: *mut u64) -> u32 {
    let [pc, address, len, ..] = unsafe { args.cast::<[u64; 7]>().read() };
    WORKERS.wait();
    assert_eq!(
        unsafe { slice::from_raw_parts(address as *const u8, len as usize) },
        b"same owner"
    );
    if pc == 1 {
        return unsafe { action(out, [EFFECT, 0, 0, 0, 7]) };
    }
    unsafe { failure.cast::<[u64; 3]>().write([30 + pc, 1, 9]) };
    1
}

unsafe extern "C" fn unexpected_effect(
    _: *mut c_void,
    _: u64,
    _: u64,
    _: u64,
    _: *const u8,
    _: usize,
    _: *mut u64,
) -> u32 {
    panic!("a successful request after the failed child must not commit")
}

#[test]
fn simultaneous_children_hold_shared_owners_and_do_not_commit_after_failure() {
    let mut scheduler = Scheduler::new(3, 1).unwrap();
    let capture: Payload = b"same owner".as_slice().into();
    let weak = Arc::downgrade(&capture);
    let first = scheduler
        .spawn(parallel_child, 0, capture.clone(), 1)
        .unwrap();
    let suppressed = scheduler
        .spawn(parallel_child, 1, capture.clone(), 1)
        .unwrap();
    let last = scheduler.spawn(parallel_child, 2, capture, 1).unwrap();
    assert_eq!(weak.strong_count(), 3);
    assert_eq!(
        unsafe { scheduler.step(Some(unexpected_effect), std::ptr::null_mut()) },
        FAILED
    );
    assert_eq!(weak.strong_count(), 0);
    assert_eq!(scheduler.join(suppressed), Err(FAILED));
    assert_eq!(step(&mut scheduler), FAILED);
    assert_eq!(
        scheduler.failures,
        [
            Failure {
                task: first,
                kind: KERNEL_FAILURE,
                site: 30,
                has_lane: 1,
                lane: 9
            },
            Failure {
                task: last,
                kind: KERNEL_FAILURE,
                site: 32,
                has_lane: 1,
                lane: 9
            },
        ]
    );
}

unsafe extern "C" fn request_effect(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
    let [pc, _, _, tag, _, _, word] = unsafe { args.cast::<[u64; 7]>().read() };
    if tag == EFFECT_DONE {
        unsafe { action(out, [FINISH, word, 0, 0, 0]) }
    } else {
        unsafe { action(out, [EFFECT, 0, 0, 0, pc]) }
    }
}

struct Trace {
    owner: thread::ThreadId,
    effects: Vec<(u64, u64)>,
}

unsafe extern "C" fn record_effect(
    context: *mut c_void,
    task: u64,
    bit: u64,
    argument: u64,
    payload: *const u8,
    len: usize,
    out: *mut u64,
) -> u32 {
    let trace = unsafe { &mut *context.cast::<Trace>() };
    assert_eq!(trace.owner, thread::current().id());
    assert_eq!(bit, 0);
    assert_eq!(unsafe { slice::from_raw_parts(payload, len) }, b"capture");
    trace.effects.push((task, argument));
    unsafe { out.write(argument + 2) };
    0
}

#[test]
fn serial_and_parallel_effects_publish_on_owner_in_order_and_check_delegation() {
    for width in [1, 3] {
        let mut scheduler = Scheduler::new(width, 1).unwrap();
        let mut trace = Trace {
            owner: thread::current().id(),
            effects: vec![],
        };
        let context = (&raw mut trace).cast();
        let capture: Payload = b"capture".as_slice().into();
        let a = scheduler
            .spawn(request_effect, 17, capture.clone(), 1)
            .unwrap();
        let b = scheduler
            .spawn(request_effect, 18, capture.clone(), 1)
            .unwrap();
        loop {
            match unsafe { scheduler.step(Some(record_effect), context) } {
                OK => {}
                IDLE => break,
                status => panic!("unexpected scheduler status {status}"),
            }
        }
        assert_eq!(trace.effects, [(a, 17), (b, 18)]);
        assert_eq!(scheduler.join(a), Ok(19));
        assert_eq!(scheduler.join(b), Ok(20));
        let denied = scheduler.spawn(request_effect, 19, capture, 2).unwrap();
        assert_eq!(
            unsafe { scheduler.step(Some(record_effect), context) },
            FAILED
        );
        assert_eq!(trace.effects, [(a, 17), (b, 18)]);
        assert_eq!(
            scheduler.failures,
            [Failure {
                task: denied,
                kind: DENIED_EFFECT,
                ..Failure::default()
            }]
        );
    }
}

#[test]
fn scope_handles_do_not_alias_other_scopes_or_channel_ids() {
    let mut first = Scheduler::new(1, 0).unwrap();
    let mut second = Scheduler::new(1, 0).unwrap();
    let ticket = first.spawn(request_effect, 0, [].into(), 0).unwrap();
    second.spawn(request_effect, 0, [].into(), 0).unwrap();
    let channel = first.channel(1).unwrap();
    assert_eq!(second.cancel(ticket), Err(INVALID));
    assert_eq!(first.cancel(channel), Err(INVALID));
    assert_eq!(first.close(ticket, 1), Err(INVALID));
    assert_eq!(second.close(channel, 1), Err(INVALID));
}
