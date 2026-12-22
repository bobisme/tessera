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
        (Scalar::Transition { state, .. }, Kind::Transition(kind)) => check_value(state, kind),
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
