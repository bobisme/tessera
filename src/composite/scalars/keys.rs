use super::runtime::{Kind, Scalar};
pub(super) use super::table_storage::Key;

impl Kind {
    pub(super) fn hashable(&self) -> bool {
        match self {
            Self::Int(_) | Self::Bool | Self::Rune | Self::String | Self::Bytes => true,
            Self::Tuple(items) => items.iter().all(Self::hashable),
            Self::Record(fields) => fields.iter().all(|(_, kind)| kind.hashable()),
            _ => false,
        }
    }

    pub(super) fn require_hashable(&self) -> Result<(), String> {
        if self.hashable() {
            Ok(())
        } else {
            Err(format!("{self} is not a hashable key"))
        }
    }

    pub(super) fn check_table_keys(&self) -> Result<(), String> {
        match self {
            Self::Map(key, value) => {
                key.require_hashable()?;
                value.check_table_keys()
            }
            Self::Set(key) => key.require_hashable(),
            Self::Seq(el) | Self::Secret(el) | Self::Option(el) | Self::Transition(el) => {
                el.check_table_keys()
            }
            Self::Result(ok, err) | Self::Stream(ok, err) => {
                ok.check_table_keys()?;
                err.check_table_keys()
            }
            Self::Tuple(items) => items.iter().try_for_each(Self::check_table_keys),
            Self::Applied(_, args) => {
                for arg in args.iter() {
                    if arg.has_stream() || arg.contains_task_control() {
                        return Err(
                            "a variant type argument cannot contain a Stream or task resource"
                                .into(),
                        );
                    }
                    arg.check_table_keys()?;
                }
                Ok(())
            }
            Self::Record(fields) => fields
                .iter()
                .try_for_each(|(_, kind)| kind.check_table_keys()),
            _ => Ok(()),
        }
    }
}

impl TryFrom<&Scalar> for Key {
    type Error = &'static str;

    fn try_from(value: &Scalar) -> Result<Self, Self::Error> {
        Ok(match value {
            Scalar::Int(x) => Self::Int(*x),
            Scalar::Bool(x) => Self::Bool(*x),
            Scalar::Rune(x) => Self::Rune(*x),
            Scalar::String(x) => Self::String(x.clone()),
            Scalar::Bytes(x) => Self::Bytes(x.clone()),
            Scalar::Tuple(items) => {
                Self::Tuple(items.iter().map(Self::try_from).collect::<Result<_, _>>()?)
            }
            Scalar::Record(fields) => Self::Record(
                fields
                    .iter()
                    .map(|(label, value)| Self::try_from(value).map(|key| (label.clone(), key)))
                    .collect::<Result<_, _>>()?,
            ),
            _ => return Err("value is not a hashable key"),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::hash::{BuildHasher, RandomState};

    #[test]
    fn equal_product_keys_hash_identically_with_each_table_seed() {
        let make = || {
            Scalar::Record(
                [(
                    "pair".into(),
                    Scalar::Tuple(
                        [
                            Scalar::String("λ".into()),
                            Scalar::Bytes([1, 2].into()),
                            Scalar::Int(42),
                        ]
                        .into(),
                    ),
                )]
                .into(),
            )
        };
        let a = Key::try_from(&make()).unwrap();
        let b = Key::try_from(&make()).unwrap();
        assert!(a == b);
        for table in [RandomState::new(), RandomState::new()] {
            assert_eq!(table.hash_one(&a), table.hash_one(&b));
        }
        assert!(Key::try_from(&Scalar::Real(-0.0)).is_err());
        assert!(Key::try_from(&Scalar::F32(0.0)).is_err());
    }
}
