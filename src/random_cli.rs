use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{self, Read};
use std::ops::Range;
use tessera::random::{Distribution, Key, element_count, row_major_index};

const USAGE: &str = "usage: tessera random key SEED
       tessera random derive KEY.json|- LABEL_JSON
       tessera random split KEY.json|- COUNT
       tessera random draw REQUESTS.json|-

Draw requests are a JSON array of {key, distribution, shape, coordinate?}.
Use {\"version\":\"uniform-i64/1\",\"lower\":0,\"upper\":10} for a bounded draw.
Omit coordinate for all elements in row-major order. Output is JSON.";
const MAX_JSON_BYTES: u64 = 8 * 1024 * 1024;
const MAX_SAMPLES: u64 = 1_000_000;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    key: Key,
    distribution: Distribution,
    shape: Vec<u64>,
    #[serde(default)]
    coordinate: Option<Vec<u64>>,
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
        let draw = request.key.prepare(request.distribution).map_err(error)?;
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
        let values = indices
            .map(|index| draw.at(index))
            .collect::<Result<Vec<_>, _>>()
            .map_err(error)?;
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
