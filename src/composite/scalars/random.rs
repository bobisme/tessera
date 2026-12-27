use super::runtime::{Kind, Scalar};
use crate::integer::Integer;
#[allow(unused_imports)]
use crate::integer::prelude::*;
use crate::random::{Distribution, FloatDistribution, Key, Label};
use crate::shared::Arc;
use std::fmt;

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct KeyValue(pub(super) Arc<Key>);

impl From<Key> for KeyValue {
    fn from(key: Key) -> Self {
        Self(key.into())
    }
}

impl fmt::Display for KeyValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&serde_json::to_string(self.0.as_ref()).expect("serializable numerical key"))
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum RandomOp {
    Key,
    Derive,
    Split,
    Int,
    UnitReal,
    SaveKey,
    RestoreKey,
    SeedKey,
}

impl RandomOp {
    pub(crate) fn named(name: &str) -> Option<Self> {
        Some(match name {
            "randomKey" => Self::Key,
            "randomDerive" => Self::Derive,
            "randomSplit" => Self::Split,
            "randomInt" => Self::Int,
            "randomUnitF64" => Self::UnitReal,
            "randomSaveKey" => Self::SaveKey,
            "randomRestoreKey" => Self::RestoreKey,
            "randomSeedKey" => Self::SeedKey,
            _ => return None,
        })
    }

    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Key => "randomKey",
            Self::Derive => "randomDerive",
            Self::Split => "randomSplit",
            Self::Int => "randomInt",
            Self::UnitReal => "randomUnitF64",
            Self::SaveKey => "randomSaveKey",
            Self::RestoreKey => "randomRestoreKey",
            Self::SeedKey => "randomSeedKey",
        }
    }

    pub(super) fn arity(self) -> usize {
        match self {
            Self::Int => 3,
            Self::Derive | Self::Split | Self::UnitReal => 2,
            _ => 1,
        }
    }

    pub(super) fn kind<'a>(
        self,
        key: &Kind,
        mut extra: impl Iterator<Item = &'a Kind>,
    ) -> Result<Kind, String> {
        use Kind::*;
        let first = extra.next();
        let second = extra.next();
        let expected = match (self, key, first, second) {
            (Self::Key, Int(_), None, None)
            | (Self::Derive, RandomKey, Some(Int(_) | String), None)
            | (Self::RestoreKey, String, None, None) => return Ok(RandomKey),
            (Self::SeedKey, Result(ok, err), None, None)
                if **ok == RandomKey && **err == RandomSeedError =>
            {
                return Ok(RandomKey);
            }
            (Self::Split, RandomKey, Some(Int(_)), None) => return Ok(Seq(RandomKey.into())),
            (Self::Int, RandomKey, Some(Int(_)), Some(Tuple(bounds)))
                if matches!(bounds.as_ref(), [Int(_), Int(_)]) =>
            {
                return Ok(Kind::INT);
            }
            (Self::UnitReal, RandomKey, Some(Int(_)), None) => return Ok(Real),
            (Self::SaveKey, RandomKey, None, None) => return Ok(String),
            (Self::Key, ..) => "Int",
            (Self::Derive, ..) => "Key and an Int or String label",
            (Self::Split, ..) => "Key and an Int count",
            (Self::Int, ..) => "Key, Int index and Int bounds",
            (Self::UnitReal, ..) => "Key and an Int index",
            (Self::SaveKey, ..) => "Key",
            (Self::RestoreKey, ..) => "String",
            (Self::SeedKey, ..) => "Result Key RandomError",
        };
        Err(format!("{} expects {expected}", self.name()))
    }

    pub(crate) fn apply(
        self,
        key: &Scalar,
        mut extra: impl Iterator<Item = Scalar>,
    ) -> Result<Scalar, String> {
        use Scalar::*;
        let first = extra.next();
        let second = extra.next();
        let index = |value: Integer| {
            let index = u64::try_from(value.word_or_error()?);
            index.map_err(|_| std::string::String::from("random index must be nonnegative"))
        };
        Ok(match (self, key, first, second) {
            (Self::Key, Int(seed), None, None) => RandomKey(
                Key::new(
                    u64::try_from(seed.word_or_error()?)
                        .map_err(|_| "random seed must be nonnegative")?,
                )
                .into(),
            ),
            (Self::Derive, RandomKey(key), Some(label), None) => {
                let label = match label {
                    Int(value) => Label::Int(value.word_or_error()?),
                    String(value) => Label::Text(value.to_string()),
                    _ => unreachable!("checked label"),
                };
                RandomKey(key.0.derive(label).into())
            }
            (Self::Split, RandomKey(key), Some(Int(count)), None) => {
                let word = count.word_or_error().ok();
                let count = word
                    .and_then(|n| u64::try_from(n).ok())
                    .filter(|&n| n <= 1_000_000)
                    .ok_or("split count must be in 0..=1000000")?;
                Seq(key
                    .0
                    .split(count)
                    .map_err(|error| error.to_string())?
                    .map(|key| RandomKey(key.into()))
                    .collect())
            }
            (Self::Int, RandomKey(key), Some(Int(i)), Some(Tuple(bounds))) => {
                let [Int(lower), Int(upper)] = bounds.as_ref() else {
                    unreachable!("checked bounds")
                };
                let (lower, upper) = (lower.word_or_error()?, upper.word_or_error()?);
                let i = index(i)?;
                Scalar::int(
                    key.0
                        .prepare(Distribution::UniformI64 { lower, upper })
                        .and_then(|draw| draw.at(i))
                        .map_err(|error| error.to_string())?,
                )
            }
            (Self::UnitReal, RandomKey(key), Some(Int(i)), None) => Real(
                key.0
                    .prepare_float(FloatDistribution::UniformF64)
                    .at(index(i)?),
            ),
            (Self::SaveKey, RandomKey(key), None, None) => String(key.to_string().into()),
            (Self::RestoreKey, String(json), None, None) => RandomKey(
                serde_json::from_str::<Key>(json)
                    .map_err(|_| "invalid or unsupported versioned random key JSON")?
                    .into(),
            ),
            (Self::SeedKey, Result(result), None, None) => {
                result
                    .as_deref()
                    .cloned()
                    .map_err(|error| match error.as_ref() {
                        RandomSeedError(error) => error.to_string(),
                        _ => unreachable!("checked random seed error"),
                    })?
            }
            _ => unreachable!("checked random operation"),
        })
    }
}
