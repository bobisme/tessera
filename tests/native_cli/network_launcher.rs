//! The tests of tasks, clocks, files and standard streams again, on the launcher
//! of programs with sockets. A launcher does not depend on the backend, so one
//! backend is enough.
#[path = "../support/network_launcher.rs"]
mod support;

fn again(filters: &[&str]) {
    let variable = super::distribution::TEST_LAUNCHER;
    support::again(filters, variable, "native-network-v1");
}

#[test]
fn tasks() {
    again(&["cranelift::task_"]);
}

/// The launcher of programs with regular expressions has more code still. What a
/// task needs of its stack depends on that.
#[test]
fn reserve_with_regular_expressions() {
    let variable = super::distribution::TEST_LAUNCHER;
    let filters = [
        "cranelift::task_reserve",
        "cranelift::task_file_reserve",
        "cranelift::task_release_reserve",
        "cranelift::task_exhausted_output",
    ];
    support::again(&filters, variable, "native-regex-v1");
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
