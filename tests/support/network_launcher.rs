//! Programs with sockets get a launcher of their own (bn-19f2). It is the
//! provider launcher and more, so everything else must work on it as well.

/// Run tests of this binary again, those whose names contain a filter, with
/// packages that have another launcher in the place of the provider launcher.
pub fn again(filters: &[&str], variable: &str, component: &str) {
    if std::env::var_os(variable).is_some() {
        return; // The whole suite runs that way already.
    }
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args(filters)
        .arg("--test-threads=4")
        .env(variable, component)
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&output.stdout);
    let errors = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{filters:?}: {text}\n{errors}");
    for filter in filters {
        assert!(
            text.contains(&format!("test {filter}")),
            "no {filter}: {text}"
        );
    }
}
