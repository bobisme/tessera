//! Keep this opt-in orthogonal to the ordered provider profile.
use super::ExecutionFailure;

pub(super) fn take(args: &mut Vec<String>) -> Result<bool, ExecutionFailure> {
    let count = args.extract_if(.., |arg| arg == "--native-tasks").count();
    if count == 0 {
        return Ok(false);
    }
    if count != 1 {
        return Err("duplicate --native-tasks".into());
    }
    // Check profile conflicts before the caller consumes the other flags.
    for profile in ["--native-fusion", "--native-snapshots", "--native-effects"] {
        if args.iter().any(|arg| {
            arg == profile
                || arg
                    .strip_prefix(profile)
                    .is_some_and(|suffix| suffix.starts_with('='))
        }) {
            return Err(format!("--native-tasks and {profile} cannot be combined").into());
        }
    }
    Ok(true)
}
