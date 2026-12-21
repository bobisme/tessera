use super::{
    collections::{check_value, linear_items},
    keys::Key,
    runtime::{Kind, Scalar},
    table_storage::Table,
    text,
};
use serde_json::{Value, json};
use std::sync::Arc;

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
    const OPERATIONS: &[Self] = &[
        Self::MapFromEntries,
        Self::GroupEntries,
        Self::MapInsert,
        Self::StoreOptionalEntry,
        Self::MapRemove,
        Self::MapGet,
        Self::MapEntries,
        Self::SetFromItems,
        Self::SetInsert,
        Self::SetRemove,
        Self::SetItems,
        Self::ContainsKey,
        Self::SerializeSorted,
        Self::Frequencies,
    ];

    pub(super) fn named(name: &str) -> Option<Self> {
        Self::OPERATIONS
            .iter()
            .copied()
            .find(|op| op.name() == name)
    }

    pub(super) fn name(self) -> &'static str {
        match self {
            Self::MapFromEntries => "mapFromEntries",
            Self::GroupEntries => "groupEntries",
            Self::MapInsert => "mapInsert",
            Self::StoreOptionalEntry => "storeOptionalEntry",
            Self::MapRemove => "mapRemove",
            Self::MapGet => "mapGet",
            Self::MapEntries => "mapEntries",
            Self::SetFromItems => "setFromItems",
            Self::SetInsert => "setInsert",
            Self::SetRemove => "setRemove",
            Self::SetItems => "setItems",
            Self::ContainsKey => "containsKey",
            Self::SerializeSorted => "serializeSorted",
            Self::Frequencies => "frequencies",
        }
    }

    pub(super) fn arity(self) -> usize {
        match self {
            Self::MapInsert | Self::StoreOptionalEntry => 3,
            Self::MapRemove
            | Self::MapGet
            | Self::SetInsert
            | Self::SetRemove
            | Self::ContainsKey => 2,
            _ => 1,
        }
    }

    pub(super) fn input_hint(self, result: Option<&Kind>) -> Option<Kind> {
        match (self, result?) {
            (Self::MapFromEntries, Kind::Map(key, value)) => Some(entries_kind(key, value)),
            (Self::SetFromItems, Kind::Set(key)) => Some(Kind::Seq(key.clone())),
            (Self::MapEntries, Kind::Seq(pair)) => match pair.as_ref() {
                Kind::Tuple(items) => match items.as_ref() {
                    [key, value] => Some(Kind::Map(key.clone().into(), value.clone().into())),
                    _ => None,
                },
                _ => None,
            },
            (Self::SetItems, Kind::Seq(key)) => Some(Kind::Set(key.clone())),
            (Self::MapInsert | Self::StoreOptionalEntry | Self::MapRemove, map @ Kind::Map(..))
            | (Self::SetInsert | Self::SetRemove, map @ Kind::Set(_)) => Some(map.clone()),
            _ => None,
        }
    }

    pub(super) fn kind<'a>(
        self,
        value: &Kind,
        mut extra: impl Iterator<Item = &'a Kind>,
    ) -> Result<Kind, String> {
        use Kind::*;
        let fail = || format!("{} does not accept {value}", self.name());
        let check = |role, expected: &Kind, actual: &Kind| {
            if expected.accepts(actual) {
                Ok(())
            } else {
                Err(format!(
                    "{} expects {role} {expected}, got {actual}",
                    self.name()
                ))
            }
        };
        Ok(match (self, value) {
            (Self::MapFromEntries | Self::GroupEntries, Seq(pair)) => {
                let Tuple(items) = pair.as_ref() else {
                    return Err(fail());
                };
                let [key, value] = items.as_ref() else {
                    return Err(fail());
                };
                key.require_hashable()?;
                let value = if self == Self::GroupEntries {
                    Kind::seq(value.clone())
                } else {
                    value.clone()
                };
                Map(key.clone().into(), value.into())
            }
            (Self::SetFromItems, _) | (Self::Frequencies, _) => {
                let key = match (self, value) {
                    (Self::Frequencies, String) => &Rune,
                    _ => value.linear_element().ok_or_else(fail)?,
                };
                key.require_hashable()?;
                if self == Self::Frequencies {
                    Map(key.clone().into(), Kind::INT.into())
                } else {
                    Set(key.clone().into())
                }
            }
            (Self::MapEntries, Map(key, value)) => entries_kind(key, value),
            (Self::SetItems, Set(key)) => Seq(key.clone()),
            (Self::SerializeSorted, Map(..) | Set(_)) if json_compatible(value) => String,
            (Self::ContainsKey, Map(key, _) | Set(key)) => {
                check("key", key, extra.next().expect("checked arity"))?;
                Bool
            }
            (
                Self::MapInsert | Self::StoreOptionalEntry | Self::MapRemove | Self::MapGet,
                Map(key, item),
            ) => {
                check("key", key, extra.next().expect("checked arity"))?;
                if self == Self::MapInsert {
                    check("value", item, extra.next().expect("checked arity"))?;
                } else if self == Self::StoreOptionalEntry {
                    check(
                        "value",
                        &Kind::Option(item.clone()),
                        extra.next().expect("checked arity"),
                    )?;
                }
                if self == Self::MapGet {
                    item.as_ref().clone()
                } else {
                    value.clone()
                }
            }
            (Self::SetInsert | Self::SetRemove, Set(key)) => {
                check("key", key, extra.next().expect("checked arity"))?;
                value.clone()
            }
            _ => return Err(fail()),
        })
    }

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
            (Self::MapEntries, Map(entries)) => Seq(entries
                .iter()
                .map(|(key, value)| Tuple([Scalar::from(key), value.clone()].into()))
                .collect()),
            (Self::SetItems, Set(items)) => {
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
            (Self::SerializeSorted, Map(_) | Set(_)) => {
                String(sorted_json(value).to_string().into())
            }
            _ => unreachable!("checked collection operation"),
        })
    }
}

fn entries_kind(key: &Kind, value: &Kind) -> Kind {
    Kind::seq(Kind::Tuple([key.clone(), value.clone()].into()))
}

fn count(table: &mut Table<Scalar>, key: Key) -> Result<(), String> {
    let Scalar::Int(count) = table.get_or_insert(key, Scalar::Int(0)) else {
        unreachable!("frequency count")
    };
    *count = count.checked_add(1).ok_or("frequency count overflow")?;
    Ok(())
}

pub(super) fn map_input(key: &Kind, item: &Kind, value: &Value) -> Result<Scalar, String> {
    let entries = value
        .as_array()
        .ok_or("expected a JSON array of map entries")?;
    let mut table = Table::default();
    for (i, entry) in entries.iter().enumerate() {
        let pair = entry
            .as_array()
            .filter(|pair| pair.len() == 2)
            .ok_or_else(|| format!("map entry {} must be a [key, value] pair", i + 1))?;
        let k = text::input(key, &pair[0]).map_err(|e| format!("map entry {} key: {e}", i + 1))?;
        let v =
            text::input(item, &pair[1]).map_err(|e| format!("map entry {} value: {e}", i + 1))?;
        table.insert(Key::try_from(&k)?, v);
    }
    Ok(Scalar::Map(table.into()))
}

pub(super) fn set_input(key: &Kind, value: &Value) -> Result<Scalar, String> {
    let items = text::input(&Kind::seq(key.clone()), value)?;
    set_from_items(linear_items(&items))
}

fn set_from_items(items: &[Scalar]) -> Result<Scalar, String> {
    let mut table = Table::default();
    for item in items {
        table.get_or_insert(Key::try_from(item)?, ());
    }
    Ok(Scalar::Set(table.into()))
}

pub(super) fn sorted_json(value: &Scalar) -> Value {
    use Scalar::*;
    match value {
        Int(n) => json!(n),
        Real(x) => json!(if *x == 0.0 { 0.0 } else { *x }),
        F32(x) => json!(if *x == 0.0 { 0.0 } else { *x }),
        Bool(b) => json!(b),
        Unit => Value::Null,
        Rune(ch) => json!(ch),
        String(s) => json!(s.as_ref()),
        Bytes(bytes) => json!(bytes.as_ref()),
        Seq(items) | Tuple(items) => Value::Array(items.iter().map(sorted_json).collect()),
        Record(fields) => Value::Object(
            fields
                .iter()
                .map(|(name, item)| (name.clone(), sorted_json(item)))
                .collect(),
        ),
        Dense { shape, cells } => json!({
            "shape": shape.as_ref(),
            "cells": cells.iter().map(sorted_json).collect::<Vec<_>>(),
        }),
        Option(None) => Value::Null,
        Option(Some(value)) => json!({"some": sorted_json(value)}),
        Result(Ok(value)) => json!({"ok": sorted_json(value)}),
        Result(Err(error)) => match error.as_ref() {
            Utf8Error(offset) => json!({"byteOffset": offset}),
            _ => json!({"err": sorted_json(error)}),
        },
        Utf8Error(offset) => json!({"byteOffset": offset}),
        IoError(failure) => match failure.error {
            super::IoError::InvalidUtf8(offset) => {
                json!({"code": "invalid_utf8", "byteOffset": offset})
            }
            error => json!(error.code()),
        },
        Variant(..) | AppendBuffer(_) => {
            unreachable!("nominal values have no sorted JSON representation")
        }
        Branded(..) => unreachable!("scoped origins have no JSON representation"),
        RandomKey(key) => json!(key.0.as_ref()),
        RandomSeedError(error) => json!(error),
        EntropyError(error) => json!(error),
        SecretBytes(_) | SigningKey(_) => unreachable!("Secret values have no JSON representation"),
        Duration(value) => json!(value.as_nanos()),
        Timestamp(value) => json!(value.unix_nanos()),
        Instant(_) => unreachable!("instants do not have a JSON representation"),
        Stream(_) => unreachable!("streams do not have a JSON representation"),
        Task(..) | Sender(_) | Receiver(_) | OwnedFile(..) => {
            unreachable!("task handles do not have a JSON representation")
        }
        Transition { stop, state } => {
            json!({ if *stop { "Stop" } else { "Continue" }: sorted_json(state) })
        }
        NativeString(_) | Path(_) | NetHandle(_) => {
            unreachable!("native values do not have a JSON representation")
        }
        Map(entries) => Value::Array(
            entries
                .sorted()
                .into_iter()
                .map(|(key, item)| {
                    Value::Array(vec![sorted_json(&Scalar::from(key)), sorted_json(item)])
                })
                .collect(),
        ),
        Set(items) => Value::Array(
            items
                .sorted()
                .into_iter()
                .map(|(key, ())| sorted_json(&Scalar::from(key)))
                .collect(),
        ),
    }
}

pub(super) fn json_compatible(kind: &Kind) -> bool {
    match kind {
        Kind::Int(_)
        | Kind::Real
        | Kind::F32
        | Kind::Bool
        | Kind::Unit
        | Kind::Rune
        | Kind::String
        | Kind::Bytes
        | Kind::Bottom
        | Kind::Utf8Error
        | Kind::IoError
        | Kind::RandomKey
        | Kind::RandomSeedError
        | Kind::EntropyError
        | Kind::Duration
        | Kind::Timestamp => true,
        Kind::Map(key, value) | Kind::Result(key, value) => {
            json_compatible(key) && json_compatible(value)
        }
        Kind::Seq(item)
        | Kind::Set(item)
        | Kind::Dense(item, _)
        | Kind::Option(item)
        | Kind::Transition(item) => json_compatible(item),
        Kind::Tuple(items) => items.iter().all(json_compatible),
        Kind::Record(fields) => fields.iter().all(|(_, kind)| json_compatible(kind)),
        // New resource and opaque types have no wire representation by default.
        _ => false,
    }
}
