use serde::{Deserialize, Serialize};
use std::{fmt, path::PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FailureClass {
    UnsupportedTarget,
    ResourceLimit,
    Arithmetic,
    Bounds,
    PredicateEvaluation,
    Precondition,
    Postcondition,
    HostAbort,
    MissingImplementation,
    MissingProvider,
    HostOperation,
    Diagnostic,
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

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct ExecutionFailure {
    pub class: FailureClass,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub operation: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub counts: Option<Box<FailureCounts>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub declaration: Option<Box<SourceSpan>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub call: Option<Box<SourceSpan>>,
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    pub related: Box<[SourceSpan]>,
}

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
}

impl From<String> for ExecutionFailure {
    fn from(message: String) -> Self {
        Self {
            class: FailureClass::Diagnostic,
            operation: None,
            target: None,
            message,
            counts: None,
            declaration: None,
            call: None,
            related: Box::default(),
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
        f.write_str(&self.message)
    }
}

impl std::error::Error for ExecutionFailure {}
