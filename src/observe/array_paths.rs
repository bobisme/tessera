/// The CPU path actually entered at a physical array site.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ArrayPath {
    Direct,
    NotEntered,
    GuardRejected(ArrayGuard),
    Empty,
    View,
    Materialized,
    FusedAttention,
    SeparateAttention,
    /// A previously produced slot supplies this result.
    Reused {
        from: usize,
    },
    DenseReduction,
    StridedReduction,
    ContiguousDot,
    GeneralContraction,
    DenseProduct,
    ColumnProduct,
    CheckedProduct,
    Avx512Product,
}

/// An explicit kernel precondition that prevented loop entry.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ArrayGuard {
    NonemptyAttentionDepthAndKeys,
    NonemptyNormalizationAxis,
    CompatibleProductDimensions,
    ValidSliceRange,
}

/// Why the optimized path was not taken.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ArrayFallback {
    Reference,
    Layout,
    ArithmeticBound,
    SimdRequirements,
    UnsupportedPrecision,
}

pub(crate) trait SelectPath {
    fn select(&mut self, path: ArrayPath, fallback: Option<ArrayFallback>);
}

impl SelectPath for () {
    #[inline(always)]
    fn select(&mut self, _: ArrayPath, _: Option<ArrayFallback>) {}
}
