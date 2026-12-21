/// Opt-in contracts for a supported CPU scalar interpreter entry.
#[derive(Clone, Copy, Debug, Default)]
pub struct ExecutionLimits {
    /// Source dispatches and iteration entries across the entire invocation.
    pub work: Option<usize>,
    /// Cumulative logical payload allocation and frame reservations.
    pub memory: Option<usize>,
    /// Require static evidence that explicit loops reach `Stop`.
    pub require_termination: bool,
}

impl ExecutionLimits {
    pub fn enabled(self) -> bool {
        self.work.is_some() || self.memory.is_some() || self.require_termination
    }
}
