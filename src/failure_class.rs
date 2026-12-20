// Shared by the interpreter and dependency-free native executables.
macro_rules! define_failure_class {
    ($(#[$attr:meta])*) => {
        failure_class_variants! {
            [$(#[$attr])*]
            UnsupportedTarget => "unsupported_target",
            ResourceLimit => "resource_limit",
            Arithmetic => "arithmetic",
            Bounds => "bounds",
            PredicateEvaluation => "predicate_evaluation",
            Precondition => "precondition",
            Postcondition => "postcondition",
            HostAbort => "host_abort",
            MissingImplementation => "missing_implementation",
            MissingProvider => "missing_provider",
            HostOperation => "host_operation",
            Diagnostic => "diagnostic",
            ReturnedError => "returned_error",
        }
    };
}

macro_rules! failure_class_variants {
    ([$($attr:tt)*] $($variant:ident => $name:literal,)*) => {
        $($attr)*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
        pub enum FailureClass {
            $($variant,)*
        }

        impl FailureClass {
            pub const fn as_str(self) -> &'static str {
                match self {
                    $(Self::$variant => $name,)*
                }
            }
        }
    };
}
