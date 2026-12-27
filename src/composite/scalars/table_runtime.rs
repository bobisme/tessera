// Shared ordered map and set primitives.
#[allow(unused_imports)]
use crate::integer::prelude::*;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TableOp {
    MapFromEntries,
    GroupEntries,
    MapInsert,
    StoreOptionalEntry,
    MapRemove,
    MapGet,
    MapEntries,
    SetFromItems,
    SetInsert,
    SetRemove,
    SetItems,
    ContainsKey,
    SerializeSorted,
    Frequencies,
}

impl TableOp {
    pub(super) fn apply(
        self,
        value: &Scalar,
        mut extras: impl Iterator<Item = Scalar>,
        kind: &Kind,
    ) -> Result<Scalar, String> {
        use Scalar::*;
        let mut key = || Key::try_from(&extras.next().expect("checked key"));
        Ok(match (self, value) {
            (Self::MapFromEntries, Seq(entries)) => {
                let mut table = Table::default();
                for entry in entries.iter() {
                    let Tuple(pair) = entry else {
                        unreachable!("checked map entry")
                    };
                    table.insert(Key::try_from(&pair[0])?, pair[1].clone());
                }
                Map(table.into())
            }
            (Self::GroupEntries, Seq(entries)) => {
                let mut groups = Table::<Vec<Scalar>>::default();
                for entry in entries.iter() {
                    let Tuple(pair) = entry else {
                        unreachable!("checked map entry")
                    };
                    groups
                        .get_or_insert(Key::try_from(&pair[0])?, Vec::new())
                        .push(pair[1].clone());
                }
                Map(groups.map_values(|items| Seq(items.into())).into())
            }
            (Self::SetFromItems, _) => set_from_items(linear_items(value))?,
            (Self::Frequencies, _) => {
                let mut table = Table::default();
                if let String(text) = value {
                    for ch in text.chars() {
                        count(&mut table, Key::Rune(ch))?;
                    }
                } else {
                    for item in linear_items(value) {
                        count(&mut table, Key::try_from(item)?)?;
                    }
                }
                Map(table.into())
            }
            (Self::MapEntries, Map(entries)) => {
                #[cfg(test)]
                super::counted::tests::list(entries.len());
                Seq(entries
                    .iter()
                    .map(|(key, value)| Tuple([Scalar::from(key), value.clone()].into()))
                    .collect())
            }
            (Self::SetItems, Set(items)) => {
                #[cfg(test)]
                super::counted::tests::list(items.len());
                Seq(items.iter().map(|(key, ())| Scalar::from(key)).collect())
            }
            (Self::MapGet, Map(table)) => table.get(&key()?).ok_or("map key is absent")?.clone(),
            (Self::ContainsKey, Map(table)) => Bool(table.get(&key()?).is_some()),
            (Self::ContainsKey, Set(table)) => Bool(table.get(&key()?).is_some()),
            (Self::MapInsert, Map(table)) => {
                let key = key()?;
                let item = extras.next().expect("checked value");
                let Kind::Map(_, expected) = kind else {
                    unreachable!("checked map result")
                };
                check_value(&item, expected)?;
                let mut result = table.clone();
                Arc::make_mut(&mut result).insert(key, item);
                Map(result)
            }
            (Self::StoreOptionalEntry, Map(table)) => {
                let key = key()?;
                let Some(Option(item)) = extras.next() else {
                    unreachable!("checked optional map value")
                };
                let mut result = table.clone();
                if let Some(item) = item {
                    let Kind::Map(_, expected) = kind else {
                        unreachable!("checked map result")
                    };
                    check_value(&item, expected)?;
                    Arc::make_mut(&mut result).insert(key, item.as_ref().clone());
                } else {
                    Arc::make_mut(&mut result).remove(&key);
                }
                Map(result)
            }
            (Self::MapRemove, Map(table)) => {
                let mut result = table.clone();
                Arc::make_mut(&mut result).remove(&key()?);
                Map(result)
            }
            (Self::SetInsert, Set(table)) => {
                let mut result = table.clone();
                Arc::make_mut(&mut result).get_or_insert(key()?, ());
                Set(result)
            }
            (Self::SetRemove, Set(table)) => {
                let mut result = table.clone();
                Arc::make_mut(&mut result).remove(&key()?);
                Set(result)
            }
            _ => unreachable!("checked collection operation"),
        })
    }
}

fn count(table: &mut Table<Scalar>, key: Key) -> Result<(), String> {
    let Scalar::Int(count) = table.get_or_insert(key, Scalar::int(0)) else {
        unreachable!("frequency count")
    };
    let mut next = count.word_or_error()?;
    super::table_storage::increment_frequency(&mut next)?;
    *count = next.into();
    Ok(())
}

fn set_from_items(items: &[Scalar]) -> Result<Scalar, String> {
    let mut table = Table::default();
    for item in items {
        table.get_or_insert(Key::try_from(item)?, ());
    }
    Ok(Scalar::Set(table.into()))
}
