use serde::{Deserialize, Serialize};
use std::{fmt, path::PathBuf};

include!("failure_class.rs");
define_failure_class! {
    #[derive(Serialize, Deserialize)]
    #[serde(rename_all = "snake_case")]
}

/// One-based line and zero-based, half-open UTF-8 byte columns.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SourceSpan {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file: Option<PathBuf>,
    pub line: usize,
    pub start: usize,
    pub end: usize,
}

impl SourceSpan {
    pub(crate) fn line(line: usize, text: &str) -> Self {
        let start = text.len() - text.trim_start().len();
        Self {
            file: None,
            line,
            start,
            end: text.trim_end().len().max(start),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct FailureCounts {
    pub unit: &'static str,
    pub observed: usize,
    pub permitted: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ExecutionFailure {
    pub class: FailureClass,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub operation: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target: Option<Box<str>>,
    pub message: String,
    /// More errors of the same program, each as a terminal shows it. `message`
    /// is the first one.
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    pub others: Box<[String]>,
    /// What a terminal shows below the errors: how many more there are, and
    /// whether `tessera fmt` adds missing imports.
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    pub notes: Box<[String]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub counts: Option<Box<FailureCounts>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub declaration: Option<Box<SourceSpan>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub call: Option<Box<SourceSpan>>,
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    pub related: Box<[SourceSpan]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cleanup: Option<Box<CleanupFailures>>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct CleanupFailures(Vec<ExecutionFailure>);

impl ExecutionFailure {
    pub fn new(
        class: FailureClass,
        operation: impl Into<String>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            class,
            operation: Some(operation.into()),
            ..Self::from(message.into())
        }
    }

    /// Split a report with several errors.
    pub fn from_report(report: &str) -> Self {
        let (mut errors, notes) = crate::modules::errors::separate(report);
        let first = errors.remove(0);
        Self {
            others: errors.into(),
            notes: notes.into(),
            ..Self::from(first)
        }
    }

    pub fn with_counts(mut self, unit: &'static str, observed: usize, permitted: usize) -> Self {
        self.counts = Some(Box::new(FailureCounts {
            unit,
            observed,
            permitted,
        }));
        self
    }

    pub fn unsupported_target(operation: &str, target: &str, message: impl Into<String>) -> Self {
        Self {
            target: Some(target.into()),
            ..Self::new(FailureClass::UnsupportedTarget, operation, message)
        }
    }

    /// Errors encountered while stopping or releasing work after the primary failure.
    pub fn cleanup(&self) -> &[ExecutionFailure] {
        self.cleanup.as_deref().map_or(&[], |failures| &failures.0)
    }

    pub(crate) fn push_cleanup(&mut self, failure: Self) {
        self.cleanup
            .get_or_insert_with(|| Box::new(CleanupFailures(Vec::new())))
            .0
            .push(failure);
    }

    pub(crate) fn annotate_task(&mut self, path: &impl std::fmt::Display) {
        use std::fmt::Write;
        write!(self.message, " [task {path}]").unwrap();
    }

    pub(crate) fn secondary_task(&mut self, path: &impl std::fmt::Display, failure: Self) {
        use std::fmt::Write;
        write!(
            self.message,
            "\nsecondary task failure at {path} ({}): {}",
            failure.class.as_str(),
            failure.message
        )
        .unwrap();
        let mut related = std::mem::take(&mut self.related).into_vec();
        related.extend(failure.declaration.iter().map(|span| (**span).clone()));
        related.extend(failure.call.iter().map(|span| (**span).clone()));
        related.extend(failure.related.iter().cloned());
        self.related = related.into();
        self.push_cleanup(failure);
    }

    pub(crate) fn map_cleanup(&mut self, map: impl FnMut(Self) -> Self) {
        if let Some(failures) = self.cleanup.as_deref_mut() {
            failures.0 = std::mem::take(&mut failures.0)
                .into_iter()
                .map(map)
                .collect();
        }
    }
}

impl From<String> for ExecutionFailure {
    fn from(message: String) -> Self {
        Self {
            class: FailureClass::Diagnostic,
            operation: None,
            target: None,
            message,
            others: Box::default(),
            notes: Box::default(),
            counts: None,
            declaration: None,
            call: None,
            related: Box::default(),
            cleanup: None,
        }
    }
}

impl From<&str> for ExecutionFailure {
    fn from(message: &str) -> Self {
        Self::from(message.to_owned())
    }
}

impl fmt::Display for ExecutionFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)?;
        for other in self.others.iter().chain(&self.notes) {
            write!(f, "\n{other}")?;
        }
        for failure in self.cleanup() {
            write!(
                f,
                "\n  cleanup ({}): {failure}",
                failure
                    .operation
                    .as_deref()
                    .unwrap_or(failure.class.as_str())
            )?;
        }
        Ok(())
    }
}

impl std::error::Error for ExecutionFailure {}
