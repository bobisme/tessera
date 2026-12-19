pub const STATS: &str = include_str!("../examples/stats.tes");
pub const ENERGY: &str = "energy(xs) ← sum (xs²)";
pub const OTHER: &str = "twice(a) ← a + a\nf(xs) ← ⟨a: sum (twice(xs)²) ∥ b: length xs⟩";
pub const PAIR: &str =
    "twice(a) ← a + a\nf(xs) ← ⟨total: sum (twice xs) ∥ energy: sum (twice(xs)²)⟩";
