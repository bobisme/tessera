use serde::{Deserialize, Serialize};
use tessera::{
    array_view::ArrayView,
    composite::{
        AdamWCheckpoint, AdamWOptions, ArrayRecord, GroupedAdamW, InputGroup, Program, TensorLeaf,
    },
    random::{FloatDistribution, Key, Label, WindowSampler},
};

pub(super) const ROWS: usize = 4;
pub(super) const CONTEXT: usize = 64;
pub(super) const PREDICTIONS: usize = ROWS * CONTEXT;
pub(super) const FLAT: &str = include_str!("../batched-symbolic.tes");

const HEAD_WIDTH: usize = 32;
const HEADS: usize = 4;
const BLOCKS: usize = 2;
const BATCH_FIELDS: [&str; 3] = ["tokens", "labels", "positions"];
const POLICY: &str = "cpu-checked-f32/1";
const GENERATION: &str = "temperature-categorical-f64/1";
pub(super) const OPTIMIZER: AdamWOptions<f32> = AdamWOptions {
    learning_rate: 0.0004,
    beta1: 0.9,
    beta2: 0.999,
    epsilon: 1e-8,
    weight_decay: 0.01,
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Shape {
    pub vocabulary: usize,
    width: usize,
    feed_forward: usize,
}

impl Shape {
    pub(super) fn standard(vocabulary: usize) -> Self {
        Self {
            vocabulary,
            width: 256,
            feed_forward: 768,
        }
    }

    #[cfg(test)]
    pub(super) fn small(vocabulary: usize) -> Self {
        Self {
            vocabulary,
            width: 3,
            feed_forward: 7,
        }
    }

    pub(super) fn parameters(self) -> Vec<(String, [usize; 2])> {
        let d = self.width;
        let f = self.feed_forward;
        let v = self.vocabulary;
        let mut slots = vec![("emb".into(), [v, d]), ("pos".into(), [CONTEXT, d])];
        for block in 1..=BLOCKS {
            for head in 1..=HEADS {
                for projection in ["q", "k", "v"] {
                    slots.push((format!("{projection}{block}{head}"), [d, HEAD_WIDTH]));
                }
                slots.push((format!("o{block}{head}"), [HEAD_WIDTH, d]));
            }
            slots.push((format!("up{block}"), [d, f]));
            slots.push((format!("down{block}"), [f, d]));
        }
        slots.push(("out".into(), [d, v]));
        slots
    }

    pub(super) fn dimensions(self, rows: usize) -> String {
        let Self {
            vocabulary,
            width,
            feed_forward,
        } = self;
        format!("batch={rows},context={CONTEXT},v={vocabulary},d={width},f={feed_forward}")
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Row {
    pub tokens: Vec<usize>,
    pub labels: Vec<usize>,
    pub positions: Vec<usize>,
}

impl Row {
    pub(super) fn shifted(window: &[usize]) -> Self {
        Self {
            tokens: window[..CONTEXT].to_vec(),
            labels: window[1..=CONTEXT].to_vec(),
            positions: (0..CONTEXT).collect(),
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Batch {
    pub offsets: [usize; ROWS],
    pub rows: [Row; ROWS],
}

impl Batch {
    pub(super) fn inputs(&self) -> Result<ArrayRecord<f32>> {
        if self.rows.iter().any(|row| {
            row.tokens.len() != CONTEXT
                || row.labels.len() != CONTEXT
                || row.positions.iter().copied().ne(0..CONTEXT)
                || row.tokens[1..] != row.labels[..CONTEXT - 1]
        }) {
            return Err("invalid shifted training row".into());
        }
        let fields = batch_columns(&self.rows)
            .into_iter()
            .zip(BATCH_FIELDS)
            .map(|(values, name)| {
                (
                    name.into(),
                    ArrayRecord::Tensor(TensorLeaf {
                        shape: vec![PREDICTIONS],
                        values,
                    }),
                )
            })
            .collect();
        Ok(ArrayRecord::Record(vec![(
            "batch".into(),
            ArrayRecord::Record(fields),
        )]))
    }
}

fn batch_columns(rows: &[Row]) -> [Vec<f32>; 3] {
    let flatten =
        |column: fn(&Row) -> &[usize]| rows.iter().flat_map(column).map(|&id| id as f32).collect();
    [
        flatten(|row| &row.tokens),
        flatten(|row| &row.labels),
        flatten(|row| &row.positions),
    ]
}

pub(super) struct Model {
    pub loss: Program,
    token_losses: Program,
    logits: Program,
    pub shape: Shape,
}

impl Model {
    pub(super) fn new(shape: Shape) -> Result<Self> {
        // Use the same forward graph as the flat gradient adapter. Select only
        // the result each caller needs; grouped autodiff supplies its own roots.
        let (signature, body) = FLAT.split_once('\n').ok_or("missing model body")?;
        let (inputs, _) = signature.split_once('→').ok_or("missing model signature")?;
        let (loss, _) = body
            .split_once("  ⟨ demb:")
            .ok_or("missing flat gradient output")?;
        let (logits, _) = loss.split_once("  loss ←").ok_or("missing model loss")?;
        Ok(Self {
            loss: Program::parse(&format!("{inputs}→ F32\n{loss}  loss\n"))?,
            token_losses: Program::parse(&format!(
                "{inputs}→ Vec F32 batch*context\n{logits}  crossEntropy(logits,labels)\n"
            ))?,
            logits: Program::parse(&format!(
                "{inputs}→ Matrix F32 batch*context v\n{logits}  logits\n"
            ))?,
            shape,
        })
    }

    pub(super) fn schema(&self) -> InputGroup {
        let input = |name: &str| (name.into(), InputGroup::Input(name.into()));
        InputGroup::Record(vec![
            (
                "batch".into(),
                InputGroup::Record(BATCH_FIELDS.iter().map(|name| input(name)).collect()),
            ),
            (
                "weights".into(),
                InputGroup::Record(
                    self.shape
                        .parameters()
                        .iter()
                        .map(|(name, _)| input(name))
                        .collect(),
                ),
            ),
        ])
    }

    pub(super) fn initial(&self, root: &Key) -> Result<Vec<ArrayView<f32>>> {
        let key = root.derive(Label::Text("initialize/1".into()));
        let mut inputs = (0..BATCH_FIELDS.len())
            .map(|_| ArrayView::from_vec(vec![PREDICTIONS], vec![0.; PREDICTIONS]))
            .collect::<std::result::Result<Vec<_>, _>>()?;
        for (slot, (_, shape)) in self.shape.parameters().into_iter().enumerate() {
            let draw = key
                .derive(Label::Int(slot as i64))
                .prepare_float(FloatDistribution::UniformF64);
            let scale = if slot == 1 { 0.02 } else { 0.032 };
            let values = (0..(shape[0] * shape[1]) as u64)
                .map(|index| {
                    let radius = (-2. * (-draw.at(2 * index)).ln_1p()).sqrt();
                    let angle = std::f64::consts::TAU * draw.at(2 * index + 1);
                    (scale * radius * angle.cos()) as f32
                })
                .collect();
            inputs.push(ArrayView::from_vec(shape.to_vec(), values)?);
        }
        Ok(inputs)
    }

    pub(super) fn validate(
        &self,
        optimizer: &GroupedAdamW<'_, '_, f32>,
        validation: &[usize],
    ) -> Result<Validation> {
        let blocks = validation.len().saturating_sub(1) / PREDICTIONS;
        if blocks == 0 {
            return Err("validation needs at least 257 tokens for 256 predictions".into());
        }
        let mut total = 0.;
        let dimensions = self.shape.dimensions(ROWS);
        let weights: Vec<_> = optimizer
            .weight_views()
            .flat_map(|v| v.iter().copied())
            .collect();
        for base in (0..blocks * PREDICTIONS).step_by(PREDICTIONS) {
            let rows = std::array::from_fn::<_, ROWS, _>(|row| {
                let start = base + row * CONTEXT;
                Row::shifted(&validation[start..=start + CONTEXT])
            });
            let mut inputs: Vec<_> = batch_columns(&rows).into_iter().flatten().collect();
            inputs.extend_from_slice(&weights);
            let output = self.token_losses.f32_output_views(&inputs, &dimensions)?;
            total += output[0]
                .view
                .iter()
                .map(|&loss| f64::from(loss))
                .sum::<f64>();
        }
        let predictions = blocks * PREDICTIONS;
        let nats = total / predictions as f64;
        Ok(Validation {
            predictions,
            nats,
            perplexity: nats.exp(),
        })
    }

    pub(super) fn generate(
        &self,
        optimizer: &GroupedAdamW<'_, '_, f32>,
        root: &Key,
        prompt: &[usize],
        count: usize,
        temperature: f64,
    ) -> Result<Vec<usize>> {
        if prompt.is_empty() || prompt.iter().any(|&id| id >= self.shape.vocabulary) {
            return Err("generation needs a nonempty prompt in the corpus alphabet".into());
        }
        if !temperature.is_finite() || temperature <= 0. {
            return Err("generation temperature must be finite and positive".into());
        }
        let draw = root
            .derive(Label::Text("generation".into()))
            .prepare_float(FloatDistribution::UniformF64);
        let mut all = prompt.to_vec();
        let mut inputs = vec![0.; 2 * CONTEXT];
        inputs.extend((0..CONTEXT).map(|i| i as f32));
        inputs.extend(
            optimizer
                .weight_views()
                .flat_map(|view| view.iter().copied()),
        );
        let dimensions = self.shape.dimensions(1);
        for index in 0..count {
            let context = &all[all.len().saturating_sub(CONTEXT)..];
            inputs[..CONTEXT].fill(0.);
            for (token, &id) in inputs.iter_mut().zip(context) {
                *token = id as f32;
            }
            let output = self.logits.f32_output_views(&inputs, &dimensions)?;
            let row = output[0].view.slice(0, context.len() - 1..context.len())?;
            let max = row.iter().copied().fold(f32::NEG_INFINITY, f32::max);
            let mass = |logit| ((f64::from(logit) - f64::from(max)) / temperature).exp();
            let total = row.iter().copied().map(mass).sum::<f64>();
            let threshold = draw.at(index as u64) * total;
            let mut cumulative = 0.;
            let mut chosen = 0;
            for (id, probability) in row.iter().copied().map(mass).enumerate() {
                if probability > 0. {
                    chosen = id;
                }
                cumulative += probability;
                if threshold < cumulative {
                    break;
                }
            }
            all.push(chosen);
        }
        Ok(all)
    }
}

pub(super) struct Validation {
    pub predictions: usize,
    pub nats: f64,
    pub perplexity: f64,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Recipe {
    version: u32,
    corpus: String,
    alphabet: String,
    shape: Shape,
    rows: usize,
    blocks: usize,
    heads: usize,
    head_width: usize,
    sampler: WindowSampler,
    generation: String,
    numerical_policy: String,
    build: String,
    // Exact F32 bits, in (rate, beta1, beta2, epsilon, decay) order.
    optimizer: [u32; 5],
}

impl Recipe {
    pub(super) fn new(
        corpus: &str,
        alphabet: &str,
        shape: Shape,
        train_len: usize,
        root: &Key,
    ) -> Self {
        Self {
            version: 1,
            corpus: corpus.into(),
            alphabet: alphabet.into(),
            shape,
            rows: ROWS,
            blocks: BLOCKS,
            heads: HEADS,
            head_width: HEAD_WIDTH,
            sampler: WindowSampler::V1 {
                key: root.clone(),
                corpus_len: train_len as u64,
                window_len: (CONTEXT + 1) as u64,
            },
            generation: GENERATION.into(),
            numerical_policy: POLICY.into(),
            build: env!("TESSERA_BUILD_ID").into(),
            optimizer: [
                OPTIMIZER.learning_rate,
                OPTIMIZER.beta1,
                OPTIMIZER.beta2,
                OPTIMIZER.epsilon,
                OPTIMIZER.weight_decay,
            ]
            .map(f32::to_bits),
        }
    }
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Checkpoint {
    recipe: Recipe,
    next_step: i32,
    snapshot: AdamWCheckpoint,
}

impl Checkpoint {
    pub(super) fn capture(recipe: Recipe, optimizer: &GroupedAdamW<'_, '_, f32>) -> Self {
        Self {
            recipe,
            next_step: optimizer.step_count(),
            snapshot: optimizer.checkpoint(),
        }
    }

    pub(super) fn restore(
        &self,
        expected: &Recipe,
        optimizer: &mut GroupedAdamW<'_, '_, f32>,
    ) -> Result<()> {
        if self.recipe != *expected || self.next_step != self.snapshot.step() {
            return Err("incompatible Shakespeare checkpoint".into());
        }
        Ok(optimizer.restore(&self.snapshot)?)
    }
}
