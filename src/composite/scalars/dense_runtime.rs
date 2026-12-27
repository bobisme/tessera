pub(super) fn check_shape(actual: &[usize], expected: &[Option<usize>]) -> Result<(), String> {
    if actual.len() == expected.len()
        && actual
            .iter()
            .zip(expected)
            .all(|(&actual, expected)| expected.is_none_or(|n| n == actual))
    {
        return Ok(());
    }
    let expected = expected
        .iter()
        .map(|n| n.map_or_else(|| "_".into(), |n| n.to_string()))
        .collect::<Vec<_>>()
        .join(", ");
    Err(format!(
        "shape {actual:?} does not match expected [{expected}]"
    ))
}

pub(super) fn check_value(value: &Scalar, expected: &Kind) -> Result<(), String> {
    match (value, expected) {
        (Scalar::Option(Some(value)), Kind::Option(kind))
        | (Scalar::Result(Ok(value)), Kind::Result(kind, _))
        | (Scalar::Result(Err(value)), Kind::Result(_, kind)) => check_value(value, kind),
        (Scalar::Transition { stop: false, state }, Kind::Transition(kind, _))
        | (Scalar::Transition { stop: true, state }, Kind::Transition(_, kind)) => {
            check_value(state, kind)
        }
        (Scalar::Dense { shape, .. }, Kind::Dense(_, expected)) => check_shape(shape, expected),
        (Scalar::Seq(items), Kind::Seq(el)) if el.has_shape() => {
            items.iter().try_for_each(|item| check_value(item, el))
        }
        (Scalar::Map(entries), Kind::Map(_, el)) if el.has_shape() => entries
            .iter()
            .try_for_each(|(_, item)| check_value(item, el)),
        (Scalar::Tuple(items), Kind::Tuple(kinds)) => items
            .iter()
            .zip(kinds.iter())
            .try_for_each(|(item, kind)| check_value(item, kind)),
        (Scalar::Record(fields), Kind::Record(kinds)) => fields
            .iter()
            .zip(kinds.iter())
            .try_for_each(|((_, item), (_, kind))| check_value(item, kind)),
        _ => Ok(()),
    }
}

/// Read the arrays in `value` as the sequences that `kind` has in their place,
/// and a sequence as a one-dimensional array if `kind` has one there.
/// An array of plain cells shares its storage.
pub(super) fn to_seq(value: &Scalar, kind: &Kind) -> Scalar {
    let nested = |kind: &Kind| {
        matches!(
            kind,
            Kind::Seq(_) | Kind::Option(_) | Kind::Result(..) | Kind::Tuple(_) | Kind::Record(_)
        )
    };
    match (value, kind) {
        (Scalar::Dense { shape, cells }, Kind::Seq(el)) => match &shape[1..] {
            [] if nested(el) => Scalar::Seq(cells.iter().map(|cell| to_seq(cell, el)).collect()),
            [] => Scalar::Seq(cells.clone().into()),
            tail => {
                let width = tail.iter().product::<usize>();
                let row = |row| {
                    let row = Scalar::Dense {
                        shape: tail.into(),
                        cells: cells[row * width..(row + 1) * width].into(),
                    };
                    to_seq(&row, el)
                };
                Scalar::Seq((0..shape[0]).map(row).collect())
            }
        },
        (Scalar::Seq(items), Kind::Dense(..)) => Scalar::Dense {
            shape: [items.len()].into(),
            cells: items[..].into(),
        },
        (Scalar::Seq(items), Kind::Seq(el)) if nested(el) => {
            Scalar::Seq(items.iter().map(|item| to_seq(item, el)).collect())
        }
        (Scalar::Option(Some(value)), Kind::Option(kind)) => {
            Scalar::Option(Some(to_seq(value, kind).into()))
        }
        (Scalar::Result(Ok(value)), Kind::Result(kind, _)) => {
            Scalar::Result(Ok(to_seq(value, kind).into()))
        }
        (Scalar::Result(Err(value)), Kind::Result(_, kind)) => {
            Scalar::Result(Err(to_seq(value, kind).into()))
        }
        (Scalar::Transition { stop, state }, Kind::Transition(next, last)) => {
            let kind = if *stop { last } else { next };
            Scalar::Transition {
                stop: *stop,
                state: to_seq(state, kind).into(),
            }
        }
        (Scalar::Tuple(items), Kind::Tuple(kinds)) => Scalar::Tuple(
            items
                .iter()
                .zip(kinds.iter())
                .map(|(item, kind)| to_seq(item, kind))
                .collect(),
        ),
        (Scalar::Record(fields), Kind::Record(kinds)) => Scalar::Record(
            fields
                .iter()
                .zip(kinds.iter())
                .map(|((label, item), (_, kind))| (label.clone(), to_seq(item, kind)))
                .collect(),
        ),
        _ => value.clone(),
    }
}

pub(super) fn update_record<'a>(
    base: &Scalar,
    updates: impl IntoIterator<Item = (usize, &'a Scalar, &'a Kind)>,
) -> Result<Scalar, String> {
    let Scalar::Record(fields) = base else {
        unreachable!("checked record update");
    };
    let mut shared = fields.clone();
    let fields = Arc::make_mut(&mut shared);
    for (index, value, expected) in updates {
        let (label, previous) = &mut fields[index];
        check_value(value, expected).map_err(|error| format!("field {label}: {error}"))?;
        *previous = value.clone();
    }
    Ok(Scalar::Record(shared))
}

pub(super) fn pack(
    elements: &[Scalar],
    expected: &[Option<usize>],
    stack_sequences: bool,
    volume: fn(&[usize]) -> Result<usize, String>,
) -> Result<Scalar, String> {
    if let [Some(count)] = expected
        && *count == elements.len()
        && !elements
            .iter()
            .any(|item| matches!(item, Scalar::Seq(_) | Scalar::Dense { .. }))
    {
        volume(&[*count])?;
        return Ok(Scalar::Dense {
            shape: [*count].into(),
            cells: elements.into(),
        });
    }
    let mut child_shape = None;
    let mut children = Vec::with_capacity(elements.len());
    for (i, element) in elements.iter().enumerate() {
        let element = match element {
            Scalar::Seq(items) if stack_sequences => pack(items, &expected[1..], true, volume)?,
            item => item.clone(),
        };
        let shape = match &element {
            Scalar::Dense { shape, .. } => shape.as_ref(),
            _ => &[],
        };
        if let Some(first) = &child_shape {
            if first != shape {
                return Err(format!(
                    "element {} has shape {shape:?}; expected {first:?}",
                    i + 1
                ));
            }
        } else {
            child_shape = Some(shape.to_vec());
        }
        children.push(element);
    }
    let mut shape = vec![elements.len()];
    if let Some(child_shape) = child_shape {
        shape.extend(child_shape);
    } else {
        for extent in &expected[1..] {
            shape.push(extent.ok_or("empty collection needs a known element shape")?);
        }
    }
    check_shape(&shape, expected)?;
    let count = volume(&shape)?;
    let mut cells = Vec::with_capacity(count);
    for child in children {
        match child {
            Scalar::Dense { cells: source, .. } => cells.extend(source.iter().cloned()),
            scalar => cells.push(scalar),
        }
    }
    Ok(Scalar::Dense {
        shape: shape.into(),
        cells: cells.into(),
    })
}
