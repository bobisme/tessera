//! The tests of tasks, clocks, files and standard streams again, on the launcher
//! of programs with sockets. A launcher does not depend on the backend, so one
//! backend is enough.
#[path = "../support/network_launcher.rs"]
mod support;

fn again(filters: &[&str]) {
    support::again(filters, super::distribution::TEST_LAUNCHER);
}

#[test]
fn tasks() {
    again(&["cranelift::task_"]);
}

#[test]
fn clocks() {
    again(&[
        "cranelift::clock_",
        "cranelift::durations",
        "cranelift::monotonic_",
        "cranelift::timestamp",
        "cranelift::wall_clock",
    ]);
}

#[test]
fn files() {
    again(&[
        "cranelift::file_effects",
        "cranelift::replacement_",
        "cranelift::text_",
        "cranelift::word_count_",
    ]);
}

#[test]
fn streams() {
    again(&[
        "cranelift::arguments",
        "cranelift::effect_",
        "cranelift::error_sets",
        "cranelift::ordered_provider",
    ]);
}
