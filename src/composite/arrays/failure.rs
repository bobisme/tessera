// Included by the interpreter and the generated CPU runtime.
impl TensorFailure {
    fn class(&self) -> FailureClass {
        match self {
            Self::Overflow | Self::Arithmetic(_) | Self::ArithmeticAt { .. } => {
                FailureClass::Arithmetic
            }
            Self::Limit(_) | Self::Large(_) | Self::LargeAt { .. } => FailureClass::ResourceLimit,
            Self::Bounds(_) => FailureClass::Bounds,
            Self::Precondition(_) | Self::InputCount { .. } => FailureClass::Precondition,
            Self::UnsupportedDerivative => FailureClass::Diagnostic,
            Self::View(error) => match error {
                ViewError::Overflow => FailureClass::Arithmetic,
                ViewError::ElementLimit(_) => FailureClass::ResourceLimit,
                ViewError::Allocation => FailureClass::HostAbort,
                _ => FailureClass::Bounds,
            },
            Self::Backward { failure, .. } => failure.class(),
        }
    }

    fn counts(&self) -> Option<(usize, usize)> {
        match self {
            Self::Limit(observed) => Some((*observed, LIMIT)),
            Self::InputCount { observed, expected } => Some((*observed, *expected)),
            Self::Backward { failure, .. } => failure.counts(),
            _ => None,
        }
    }

    fn backward_slot(&self) -> Option<usize> {
        match self {
            Self::Backward { slot, .. } => Some(*slot),
            _ => None,
        }
    }
}
