/// AdamW hyperparameters, in the same precision as the weights.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AdamWOptions<T> {
    pub learning_rate: T,
    pub beta1: T,
    pub beta2: T,
    pub epsilon: T,
    pub weight_decay: T,
}

pub(super) trait AdamFloat: Element + Copy + std::fmt::Debug {
    fn valid_options(options: &AdamWOptions<Self>) -> bool;
    fn corrections(options: &AdamWOptions<Self>, step: i32) -> (Self, Self);
    fn update(
        values: (Self, Self, Self, Self),
        options: &AdamWOptions<Self>,
        corrections: (Self, Self),
    ) -> Option<(Self, Self, Self)>;
    fn bits(self) -> u64;
    fn from_bits_checked(bits: u64) -> Option<Self>;
}

macro_rules! adam_math {
    ($ty:ty, $bits:ty) => {
        impl Default for AdamWOptions<$ty> {
            fn default() -> Self {
                Self {
                    learning_rate: 0.001,
                    beta1: 0.9,
                    beta2: 0.999,
                    epsilon: 1e-8,
                    weight_decay: 0.01,
                }
            }
        }

        impl AdamFloat for $ty {
            fn valid_options(o: &AdamWOptions<Self>) -> bool {
                o.learning_rate.is_finite()
                    && o.learning_rate > 0.
                    && (0. ..1.).contains(&o.beta1)
                    && (0. ..1.).contains(&o.beta2)
                    && o.epsilon.is_finite()
                    && o.epsilon > 0.
                    && o.weight_decay.is_finite()
                    && o.weight_decay >= 0.
            }

            fn corrections(o: &AdamWOptions<Self>, step: i32) -> (Self, Self) {
                (1. - o.beta1.powi(step), 1. - o.beta2.powi(step))
            }

            fn update(
                (weight, first, second, grad): (Self, Self, Self, Self),
                o: &AdamWOptions<Self>,
                (c1, c2): (Self, Self),
            ) -> Option<(Self, Self, Self)> {
                let first = o.beta1 * first + (1. - o.beta1) * grad;
                let second = o.beta2 * second + (1. - o.beta2) * grad * grad;
                let numerator = first / c1;
                let denominator = (second / c2).sqrt() + o.epsilon;
                let weight =
                    weight - o.learning_rate * (numerator / denominator + o.weight_decay * weight);
                [weight, first, second, numerator, denominator]
                    .into_iter()
                    .all(Self::is_finite)
                    .then_some((weight, first, second))
            }

            fn bits(self) -> u64 {
                self.to_bits().into()
            }

            fn from_bits_checked(bits: u64) -> Option<Self> {
                let bits = <$bits>::try_from(bits).ok()?;
                let value = Self::from_bits(bits);
                value.is_finite().then_some(value)
            }
        }
    };
}

adam_math!(f32, u32);
adam_math!(f64, u64);
