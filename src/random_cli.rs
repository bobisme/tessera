use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{self, Read};
use std::ops::Range;
use tessera::modules::{EffectBindings, EffectGrants, OsSeedProvider};
use tessera::random::{
    Distribution, FloatDistribution, Key, WindowCursor, WindowSampler, element_count,
    row_major_index,
};

const USAGE: &str = "usage: tessera random key SEED
       tessera random system-seed
       tessera random derive KEY.json|- LABEL_JSON
       tessera random split KEY.json|- COUNT
       tessera random draw REQUESTS.json|-
       tessera random windows REQUEST.json|-
       tessera random window-next REQUEST.json|-

System-seed requests an OS seed for numerical sampling and prints a reusable key.
Draw requests are a JSON array of {key, distribution, shape, coordinate?}.
Use {\"version\":\"uniform-i64/1\",\"lower\":0,\"upper\":10} for a bounded draw.
Use {\"version\":\"uniform-f64/1\"} for a unit binary64 draw.
Omit coordinate for all elements in row-major order.
Windows reads {sampler, positions:[{step,row},...]} and returns offsets in that order.
Window-next reads {cursor:{sampler,next_step}, steps, rows} and returns
{cursor, rows, offsets}, with one offset array per step.
A sampler is {version:\"windows/1\", key, corpus_len, window_len}.";
const MAX_JSON_BYTES: u64 = 8 * 1024 * 1024;
const MAX_SAMPLES: u64 = 1_000_000;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    key: Key,
    distribution: RequestDistribution,
    shape: Vec<u64>,
    #[serde(default)]
    coordinate: Option<Vec<u64>>,
}

#[derive(Clone, Copy, Deserialize, Eq, Ord, PartialEq, PartialOrd)]
#[serde(tag = "version", deny_unknown_fields)]
enum RequestDistribution {
    #[serde(rename = "uniform-i64/1")]
    UniformI64 { lower: i64, upper: i64 },
    #[serde(rename = "uniform-f64/1")]
    UniformF64,
}

#[derive(Serialize)]
#[serde(untagged)]
enum Samples {
    Integers(Vec<i64>),
    Floats(Vec<f64>),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WindowsRequest {
    sampler: WindowSampler,
    positions: Vec<WindowPosition>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WindowPosition {
    step: u64,
    row: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WindowNextRequest {
    cursor: WindowCursor,
    steps: u64,
    rows: Vec<u64>,
}

#[derive(Serialize)]
struct WindowNextResponse<'a> {
    cursor: WindowCursor,
    rows: &'a [u64],
    offsets: Vec<Vec<i64>>,
}

impl Request {
    fn indices(&self) -> Result<Range<u64>, tessera::random::Error> {
        if let Some(coordinate) = &self.coordinate {
            let index = row_major_index(&self.shape, coordinate)?;
            // A valid coordinate is strictly below the representable count.
            Ok(index..index + 1)
        } else {
            Ok(0..element_count(&self.shape)?)
        }
    }
}

#[derive(Default)]
struct Coverage {
    prefix_end: u64,
    points: BTreeSet<u64>,
}

impl Coverage {
    fn record(&mut self, indices: Range<u64>) -> bool {
        if indices.start == 0 {
            let overlaps =
                self.prefix_end != 0 || self.points.range(..indices.end).next().is_some();
            self.prefix_end = self.prefix_end.max(indices.end);
            overlaps
        } else {
            // Coordinate requests have exactly one index.
            indices.start < self.prefix_end || !self.points.insert(indices.start)
        }
    }
}

pub fn run(args: &[String]) -> Result<String, String> {
    match args {
        [help] if help == "--help" => Ok(USAGE.into()),
        [key, seed] if key == "key" => {
            json(&Key::new(seed.parse().map_err(|_| "expected a u64 seed")?))
        }
        [command] if command == "system-seed" => {
            let grants = EffectGrants::default().random_system();
            let mut provider = OsSeedProvider;
            let key = EffectBindings::new(&mut provider, &grants, &grants, &grants)
                .system_seed()
                .map_err(|error| error.to_string())?
                .map_err(|error| error.to_string())?;
            json(&key)
        }
        [derive, path, label] if derive == "derive" => {
            let key: Key = read_json(path)?;
            let label = serde_json::from_str(label).map_err(|e| format!("invalid label: {e}"))?;
            json(&key.derive(label))
        }
        [split, path, count] if split == "split" => {
            let key: Key = read_json(path)?;
            let count = count.parse().map_err(|_| "expected a u64 split count")?;
            let children = key.split(count).map_err(|e| e.to_string())?;
            // Each child adds at most 32 encoded bytes to the parent's JSON.
            let bytes_per_child = json(&key)?.len() as u64 + 32;
            if count > (MAX_JSON_BYTES - 2) / bytes_per_child {
                return Err("split output would exceed the 8 MiB CLI budget".into());
            }
            json(&children.collect::<Vec<_>>())
        }
        [draw, path] if draw == "draw" => draw_batch(&read_json::<Vec<Request>>(path)?),
        [windows, path] if windows == "windows" => windows_at(read_json(path)?),
        [next, path] if next == "window-next" => window_next(read_json(path)?),
        _ => Err(USAGE.into()),
    }
}

fn draw_batch(requests: &[Request]) -> Result<String, String> {
    let mut seen = BTreeMap::<_, Coverage>::new();
    let mut responses = Vec::with_capacity(requests.len());
    let mut warnings = Vec::new();
    let mut remaining = MAX_SAMPLES;
    for (offset, request) in requests.iter().enumerate() {
        let number = offset + 1;
        let error = |error| format!("request {number}: {error}");
        let integer_draw = match request.distribution {
            RequestDistribution::UniformI64 { lower, upper } => Some(
                request
                    .key
                    .prepare(Distribution::UniformI64 { lower, upper })
                    .map_err(error)?,
            ),
            RequestDistribution::UniformF64 => None,
        };
        let indices = request.indices().map_err(error)?;
        remaining = remaining
            .checked_sub(indices.end - indices.start)
            .ok_or_else(|| format!("request {number}: batch exceeds {MAX_SAMPLES} samples"))?;

        if !indices.is_empty()
            && seen
                .entry((&request.key, request.distribution))
                .or_default()
                .record(indices.clone())
        {
            warnings.push(number);
        }
        let values = match integer_draw {
            Some(draw) => Samples::Integers(
                indices
                    .map(|index| draw.at(index))
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(error)?,
            ),
            None => {
                let draw = request.key.prepare_float(FloatDistribution::UniformF64);
                Samples::Floats(indices.map(|index| draw.at(index)).collect())
            }
        };
        responses.push(values);
    }
    let output = json(&responses)?;
    for number in warnings {
        eprintln!(
            "warning: request {number} reuses a random key, distribution and element index from an earlier request"
        );
    }
    Ok(output)
}

fn windows_at(request: WindowsRequest) -> Result<String, String> {
    if request.positions.len() as u64 > MAX_SAMPLES {
        return Err(format!("batch exceeds {MAX_SAMPLES} windows"));
    }
    let offsets = request
        .sampler
        .offsets(
            request
                .positions
                .into_iter()
                .map(|position| (position.step, position.row)),
        )
        .and_then(Iterator::collect::<Result<Vec<_>, _>>)
        .map_err(|error| error.to_string())?;
    json(&offsets)
}

fn window_next(request: WindowNextRequest) -> Result<String, String> {
    let WindowNextRequest {
        cursor,
        steps,
        rows,
    } = request;
    let (interval, advanced) = cursor.advance(steps).map_err(|error| error.to_string())?;
    if steps > MAX_SAMPLES || steps.saturating_mul(rows.len() as u64) > MAX_SAMPLES {
        return Err(format!("batch exceeds {MAX_SAMPLES} steps or windows"));
    }
    let positions = interval.flat_map(|step| rows.iter().map(move |&row| (step, row)));
    let mut draws = cursor
        .sampler
        .offsets(positions)
        .map_err(|error| error.to_string())?;
    let offsets = (0..steps)
        .map(|_| draws.by_ref().take(rows.len()).collect())
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| error.to_string())?;
    json(&WindowNextResponse {
        cursor: advanced,
        rows: &rows,
        offsets,
    })
}

fn read_json<T: DeserializeOwned>(path: &str) -> Result<T, String> {
    let mut bytes = Vec::new();
    let read = |reader: &mut dyn Read, bytes: &mut Vec<u8>| {
        reader.take(MAX_JSON_BYTES + 1).read_to_end(bytes)
    };
    let result = if path == "-" {
        read(&mut io::stdin().lock(), &mut bytes)
    } else {
        let mut file = File::open(path).map_err(|e| format!("{path}: {e}"))?;
        read(&mut file, &mut bytes)
    };
    let len = result.map_err(|e| format!("{path}: {e}"))?;
    if len as u64 > MAX_JSON_BYTES {
        return Err(format!("{path}: random JSON input exceeds 8 MiB"));
    }
    serde_json::from_slice(&bytes).map_err(|e| format!("{path}: {e}"))
}

fn json(value: &impl Serialize) -> Result<String, String> {
    serde_json::to_string(value).map_err(|e| e.to_string())
}
