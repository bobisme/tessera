//! Programs and generated inputs shared by the stock and packaged
//! differential suites, so both run the same cases.
use tessera::FailureClass;

const SEEDS: [u64; 4] = [0, 1, 42, 0x9e3779b97f4a7c15];
const FLOAT_SUM: &str = "tests/fixtures/backends/sum-f32.tes";

#[derive(Clone, Copy, Debug)]
pub struct Failure {
    pub class: FailureClass,
    pub operation: &'static str,
}

const INVALID_ID: Failure = Failure {
    class: FailureClass::Bounds,
    operation: "embedding",
};
const ABS_AT_ZERO: Failure = Failure {
    class: FailureClass::Arithmetic,
    operation: "abs",
};
const SUM_OVERFLOW: Failure = Failure {
    class: FailureClass::Arithmetic,
    operation: "sum",
};
const MAP_OVERFLOW: Failure = Failure {
    class: FailureClass::Arithmetic,
    operation: "multiply",
};

pub enum TreeDifference {
    Cancellation,
    AvoidsOrderedOverflow,
}

pub struct Case {
    pub seed: u64,
    pub label: &'static str,
    pub dims: String,
    pub input: String,
    pub failure: Option<Failure>,
    pub tree_difference: Option<TreeDifference>,
}

impl Case {
    pub fn context(&self, source: &str, target: &str) -> String {
        format!(
            "{source} {target} {}: seed={} dims={} input={:?}",
            self.label, self.seed, self.dims, self.input,
        )
    }
}

pub struct Program {
    pub source: &'static str,
    pub cases: fn(u64) -> Vec<Case>,
    pub gpu: bool,
}

pub fn case(seed: u64, label: &'static str, dims: &str, input: impl ToString) -> Case {
    Case {
        seed,
        label,
        dims: dims.into(),
        input: input.to_string(),
        failure: None,
        tree_difference: None,
    }
}

fn rejected(mut case: Case, failure: Failure) -> Case {
    case.failure = Some(failure);
    case
}

fn samples(seed: u64, count: usize) -> Vec<i32> {
    // Stable ordinary test data, independent of library and host RNG versions.
    let mut state = seed;
    (0..count)
        .map(|_| {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
            ((state >> 32) % 101) as i32 - 50
        })
        .collect()
}

fn words<T: ToString>(values: impl IntoIterator<Item = T>) -> String {
    values
        .into_iter()
        .map(|x| x.to_string())
        .collect::<Vec<_>>()
        .join(" ")
}

fn helpers(seed: u64) -> Vec<Case> {
    vec![
        case(
            seed,
            "different extents",
            "n=2,m=3",
            words(samples(seed, 5)),
        ),
        case(
            seed,
            "empty first extent",
            "n=0,m=2",
            words(samples(seed, 2)),
        ),
        case(
            seed,
            "empty second extent",
            "n=2,m=0",
            words(samples(seed, 2)),
        ),
        case(seed, "both extents empty", "n=0,m=0", ""),
    ]
}

fn lookup(seed: u64) -> Vec<Case> {
    let table = words(samples(seed, 6));
    let id = seed % 3;
    let mut cases = vec![
        case(
            seed,
            "repeated ID",
            "v=3,d=2,t=2",
            format!("{table} {id} {id}"),
        ),
        case(seed, "no IDs", "v=3,d=2,t=0", &table),
        case(seed, "empty vocabulary with no IDs", "v=0,d=2,t=0", ""),
    ];
    for (label, input) in [
        ("negative ID", "-1"),
        ("upper-bound ID", "3"),
        ("fractional ID", "0.5"),
    ] {
        cases.push(rejected(
            case(seed, label, "v=3,d=2,t=1", format!("{table} {input}")),
            INVALID_ID,
        ));
    }
    cases.push(rejected(
        case(seed, "ID in an empty vocabulary", "v=0,d=2,t=1", 0),
        INVALID_ID,
    ));
    cases
}

fn gradient(seed: u64) -> Vec<Case> {
    let values = samples(seed, 7)
        .into_iter()
        .map(|x| if x >= 0 { x + 1 } else { x });
    vec![
        case(seed, "away from zero", "n=7", words(values)),
        case(seed, "empty gradient", "n=0", ""),
        rejected(case(seed, "abs at zero", "n=1", 0), ABS_AT_ZERO),
    ]
}

fn energy(seed: u64) -> Vec<Case> {
    let values = samples(seed, 257)
        .into_iter()
        .map(|x| f32::from(x as i16) / 251.);
    vec![
        case(seed, "cross-block F32 reduction", "n=257", words(values)),
        case(seed, "empty sum", "n=0", ""),
        rejected(case(seed, "F32 map overflow", "n=1", "3e38"), MAP_OVERFLOW),
    ]
}

fn float_sum(seed: u64) -> Vec<Case> {
    let mut cancellation = case(seed, "documented cancellation", "n=3", "1e20 -1e20 1");
    cancellation.tree_difference = Some(TreeDifference::Cancellation);
    let mut overflow = rejected(
        case(seed, "ordered overflow", "n=3", "3e38 3e38 -3e38"),
        SUM_OVERFLOW,
    );
    overflow.tree_difference = Some(TreeDifference::AvoidsOrderedOverflow);
    vec![cancellation, overflow]
}

fn int_sum(seed: u64) -> Vec<Case> {
    vec![
        case(seed, "small integers", "n=5", words(samples(seed, 5))),
        case(seed, "empty sum", "n=0", ""),
        rejected(
            case(seed, "i64 sum overflow", "n=2", format!("{} 1", i64::MAX)),
            SUM_OVERFLOW,
        ),
    ]
}

fn first_failure(seed: u64) -> Vec<Case> {
    vec![
        rejected(
            case(seed, "bad ID before overflow", "v=1,d=1,t=1", "3e38 -1"),
            INVALID_ID,
        ),
        rejected(
            case(seed, "overflow after valid ID", "v=1,d=1,t=1", "3e38 0"),
            MAP_OVERFLOW,
        ),
    ]
}

pub const PROGRAMS: [Program; 7] = [
    Program {
        source: "tests/fixtures/backends/repeated-helper.tes",
        cases: helpers,
        gpu: false,
    },
    Program {
        source: "tests/fixtures/backends/lookup.tes",
        cases: lookup,
        gpu: false,
    },
    Program {
        source: "tests/fixtures/backends/abs-gradient.tes",
        cases: gradient,
        gpu: true,
    },
    Program {
        source: "examples/energy.tes",
        cases: energy,
        gpu: true,
    },
    Program {
        source: FLOAT_SUM,
        cases: float_sum,
        gpu: true,
    },
    Program {
        source: "tests/fixtures/backends/sum-word.tes",
        cases: int_sum,
        gpu: false,
    },
    Program {
        source: "tests/fixtures/backends/first-failure.tes",
        cases: first_failure,
        gpu: false,
    },
];

pub fn cases(program: &Program) -> impl Iterator<Item = Case> + '_ {
    let selected = std::env::var("TESSERA_DIFF_SEED").ok().map(|seed| {
        seed.parse::<u64>()
            .expect("TESSERA_DIFF_SEED must be a decimal u64")
    });
    // An explicit seed can replay any generated draw, not just the checked-in seeds.
    selected
        .map_or_else(|| SEEDS.to_vec(), |seed| vec![seed])
        .into_iter()
        .flat_map(program.cases)
}
