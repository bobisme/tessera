// Shape and tie admission shared by the host API and the native launcher.
fn bind_group<'a, T: Element, E>(
    ordered: &mut [Tensor<T>],
    inputs: impl IntoIterator<Item = (&'a str, impl ExactSizeIterator<Item = &'a str>)>,
    roots: &[usize],
    failure: impl Fn(&str, TensorFailure) -> E,
) -> Result<Bindings, E> {
    let (env, names) = bind_view_shapes(
        ordered
            .iter()
            .zip(inputs)
            .map(|(tensor, (name, axes))| (name, axes, tensor.shape.as_slice())),
        &failure,
    )?;
    for (i, &root) in roots.iter().enumerate() {
        if i == root {
            continue;
        }
        let (a, b) = (&ordered[i], &ordered[root]);
        let same_view =
            a.shares_storage(b) && a.base_offset() == b.base_offset() && a.strides() == b.strides();
        if a.shape != b.shape
            || (!same_view && !a.values().zip(b.values()).all(|(a, b)| a.same_value(b)))
        {
            return Err(failure(
                "input_group",
                TensorFailure::precondition(format!(
                    "tied inputs {} and {} must have identical shapes and values",
                    names[root], names[i]
                )),
            ));
        }
        ordered[i] = ordered[root].clone();
    }
    Ok(env)
}

fn bind_view_shapes<'a, 'shape, E>(
    inputs: impl IntoIterator<
        Item = (
            &'a str,
            impl ExactSizeIterator<Item = &'a str>,
            &'shape [usize],
        ),
    >,
    failure: &impl Fn(&str, TensorFailure) -> E,
) -> Result<(Bindings, Vec<&'a str>), E> {
    let mut env = Bindings::new();
    let mut products = Vec::new();
    let names = inputs
        .into_iter()
        .map(|(name, axes, shape)| {
            let invalid = |message| failure("input_shape", TensorFailure::precondition(message));
            if shape.len() != axes.len() {
                return Err(invalid(format!(
                    "{name}: expected rank {}, got {}",
                    axes.len(),
                    shape.len()
                )));
            }
            for (axis, &actual) in axes.zip(shape) {
                if axis.contains('*') {
                    products.push((name, axis, actual));
                    continue;
                }
                let expected = match axis.parse::<usize>() {
                    Ok(n) => n,
                    Err(_) => *env.entry(axis.into()).or_insert(actual),
                };
                if actual != expected {
                    return Err(invalid(format!(
                        "{name}: extent {axis} is {actual}, expected {expected}"
                    )));
                }
            }
            Ok(name)
        })
        .collect::<Result<Vec<_>, _>>()?;
    let shape_failure = |error| failure("input_shape", error);
    while !products.is_empty() {
        let count = products.len();
        let mut pending = Vec::new();
        for (name, axis, actual) in products {
            let mut known = Vec::new();
            let mut missing = Vec::new();
            for factor in axis.split('*') {
                if let Some(value) = factor.parse().ok().or_else(|| env.get(factor).copied()) {
                    known.push(value);
                } else {
                    missing.push(factor);
                }
            }
            let product = volume_checked(&known).map_err(shape_failure)?;
            match missing.as_slice() {
                [] if actual == product => (),
                [] => {
                    return Err(shape_failure(TensorFailure::precondition(format!(
                        "{name}: extent {axis} is {actual}, expected {product}"
                    ))));
                }
                &[factor] if product != 0 => {
                    if !actual.is_multiple_of(product) {
                        return Err(shape_failure(TensorFailure::precondition(format!(
                            "{name}: extent {axis} is {actual}, not divisible by {product}"
                        ))));
                    }
                    env.insert(factor.into(), actual / product);
                }
                _ => pending.push((name, axis, actual)),
            }
        }
        if pending.len() == count {
            let (name, axis, _) = pending[0];
            return Err(shape_failure(TensorFailure::precondition(format!(
                "{name}: ambiguous extent {axis}"
            ))));
        }
        products = pending;
    }
    Ok((env, names))
}
