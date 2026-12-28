// Included by the interpreter and the generated CPU runtime.
impl TensorFailure {
    fn class(&self) -> FailureClass {
        match self {
            Self::Overflow
            | Self::Arithmetic(_)
            | Self::ArithmeticAt { .. }
            | Self::ArithmeticIn { .. } => FailureClass::Arithmetic,
            Self::Limit(_) | Self::Large(_) | Self::LargeAt { .. } | Self::LargeIn { .. } => {
                FailureClass::ResourceLimit
            }
            Self::Bounds(_) => FailureClass::Bounds,
            Self::Precondition(_) | Self::InputCount { .. } => FailureClass::Precondition,
            Self::View(error) => match error {
                ViewError::Overflow => FailureClass::Arithmetic,
                ViewError::ElementLimit(_) => FailureClass::ResourceLimit,
                ViewError::Allocation => FailureClass::HostAbort,
                _ => FailureClass::Bounds,
            },
        }
    }

    fn counts(&self) -> Option<(usize, usize)> {
        match self {
            Self::Limit(observed) => Some((*observed, LIMIT)),
            Self::InputCount { observed, expected } => Some((*observed, *expected)),
            _ => None,
        }
    }
}
