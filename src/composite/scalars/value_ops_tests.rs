//! Arithmetic on whole rows of cells gives what the rules give cell by cell. The
//! functions here are the algorithm that it replaced (bn-1mae7): one call of
//! [`Binary::apply`] for each cell, whose place in each operand is computed from
//! its index.
use super::{
    super::arrays::checked_volume,
    Binary, Kind, Scalar,
    value_ops::{axes, elementwise, linear_items, mask, merge_extent, reduce},
};

fn cells_and_shape(value: &Scalar) -> (&[Scalar], &[usize]) {
    match value {
        Scalar::Dense { shape, cells } => (cells, shape),
        scalar => (std::slice::from_ref(scalar), &[]),
    }
}

fn each_cell(
    a: &Scalar,
    b: &Scalar,
    combine: impl Fn(usize, &Scalar, &Scalar) -> Result<Scalar, String>,
) -> Result<Scalar, String> {
    let ((a, shape_a), (b, shape_b)) = (cells_and_shape(a), cells_and_shape(b));
    let rank = shape_a.len().max(shape_b.len());
    let shape = axes(shape_a, 1, rank)
        .zip(axes(shape_b, 1, rank))
        .map(|(a, b)| merge_extent(a, b))
        .collect::<Option<Vec<_>>>()
        .ok_or_else(|| format!("cannot broadcast shapes {shape_a:?} and {shape_b:?}"))?;
    let place = |own: &[usize], index: usize| {
        let (mut index, mut at, mut stride) = (index, 0, 1);
        for (extent, own) in shape
            .iter()
            .zip(axes(own, 1, rank).collect::<Vec<_>>())
            .rev()
        {
            at += index % extent % own * stride;
            index /= extent;
            stride *= own;
        }
        at
    };
    let cells = (0..checked_volume(&shape)?)
        .map(|at| combine(at, &a[place(shape_a, at)], &b[place(shape_b, at)]))
        .collect::<Result<_, _>>()?;
    Ok(Scalar::Dense {
        shape: shape.into(),
        cells,
    })
}

/// A failure is the index of the item for floats, and "whole" for whole numbers,
/// whose total only has to fit at the end.
fn total(op: Binary, value: &Scalar, cell: &Kind) -> Result<Scalar, String> {
    if !matches!(cell, Kind::Real | Kind::F32) {
        let start = Scalar::int(i64::from(op == Binary::Mul));
        // Ints have no limit here.
        let all = linear_items(value)
            .iter()
            .try_fold(start, |all, item| op.apply(all, item.clone(), Kind::INT));
        let all = all.unwrap();
        let Scalar::Int(number) = &all else {
            unreachable!("whole numbers");
        };
        let word = number.word_or_error().ok();
        let fits = match cell {
            Kind::U8 => word.is_some_and(|word| (0..=255).contains(&word)),
            Kind::Int(_) => true,
            _ => word.is_some(),
        };
        return if fits { Ok(all) } else { Err("whole".into()) };
    }
    let start = i8::from(op == Binary::Mul);
    let start = match cell {
        Kind::Real => Scalar::Real(start.into()),
        Kind::F32 => Scalar::F32(start.into()),
        _ => Scalar::int(start.into()),
    };
    linear_items(value)
        .iter()
        .enumerate()
        .try_fold(start, |total, (at, item)| {
            // Which failure it is follows from the type.
            let next = op.apply(total, item.clone(), cell.clone());
            next.map_err(|_| at.to_string())
        })
}

/// Every bit of a result. Debug tells -0.0 from 0.0.
fn shown(result: &Result<Scalar, String>) -> String {
    format!("{result:?}")
}

struct Random(u64);

impl Random {
    fn below(&mut self, end: usize) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        ((self.0 >> 33) % end as u64) as usize
    }

    fn pick<T: Copy>(&mut self, items: &[T]) -> T {
        items[self.below(items.len())]
    }

    /// A number that a value of this kind can be. One in `rare` is at an end.
    fn number(&mut self, kind: &Kind, rare: usize) -> Scalar {
        let end = self.below(rare) == 0;
        match kind {
            Kind::Real if end => {
                Scalar::Real(self.pick(&[1e308, -1e308, 0.0, 1e-308, f64::MIN_POSITIVE]))
            }
            Kind::Real => Scalar::Real(self.pick(&[-0.0, 0.1, 0.2, 1.5, -3.0, 1e16, -1e16, 7.0])),
            Kind::F32 if end => Scalar::F32(self.pick(&[3e38, -3e38, 0.0, 1e-38])),
            Kind::F32 => Scalar::F32(self.pick(&[-0.0, 0.1, 0.2, 1.5, -3.0, 16_777_216.0])),
            Kind::U8 if end => Scalar::int(self.pick(&[255, 200, 128])),
            Kind::U8 => Scalar::int(self.pick(&[0, 1, 2, 3, 5])),
            _ if end => Scalar::int(self.pick(&[i64::MAX, i64::MIN, 1 << 62, (1 << 53) + 1, 0])),
            _ => Scalar::int(self.pick(&[0, 1, 2, 3, -1, -7, 40])),
        }
    }

    fn array(&mut self, kind: &Kind, shape: &[usize], rare: usize) -> Scalar {
        if shape.is_empty() {
            return self.number(kind, rare);
        }
        let count = shape.iter().product();
        Scalar::Dense {
            shape: shape.into(),
            cells: (0..count).map(|_| self.number(kind, rare)).collect(),
        }
    }
}

#[test]
fn rows_of_cells_follow_the_rules() {
    let mut random = Random(5);
    let mut seen = [0; 3];
    for _ in 0..30_000 {
        // The kind of the result, and of each operand.
        let (cell, kinds) = match random.below(7) {
            0 => (Kind::Real, [Kind::Real, Kind::Real]),
            1 => (Kind::F32, [Kind::F32, Kind::F32]),
            2 => (Kind::I64, [Kind::I64, Kind::I64]),
            3 => (Kind::U8, [Kind::U8, Kind::U8]),
            4 => (Kind::Real, [Kind::Real, Kind::INT]),
            5 => (Kind::Real, [Kind::INT, Kind::INT]),
            _ => (Kind::INT, [Kind::INT, Kind::INT]),
        };
        let op = if cell == Kind::Real && kinds == [Kind::INT, Kind::INT] {
            Binary::Div
        } else if matches!(cell, Kind::Real | Kind::F32) {
            random.pick(&[Binary::Add, Binary::Sub, Binary::Mul, Binary::Div])
        } else {
            random.pick(&[Binary::Add, Binary::Sub, Binary::Mul])
        };
        let rare = random.pick(&[4, 40, 1000]);
        let base: Vec<_> = (0..4).map(|_| random.pick(&[1, 2, 3, 3, 4, 7])).collect();
        let [a, b] = kinds.clone().map(|kind| {
            let rank = random.below(5);
            let mut shape = base[4 - rank..].to_vec();
            for extent in &mut shape {
                match random.below(12) {
                    0..3 => *extent = 1,
                    3 => *extent = 0,
                    4 => *extent += 1,
                    _ => {}
                }
            }
            let kind = if random.below(9) == 0 && cell == Kind::Real {
                &Kind::INT
            } else {
                &kind
            };
            random.array(kind, &shape, rare)
        });
        if !matches!(
            (&a, &b),
            (Scalar::Dense { .. }, _) | (_, Scalar::Dense { .. })
        ) {
            continue;
        }
        let expected = each_cell(&a, &b, |at, a, b| {
            let value = op.apply(a.clone(), b.clone(), cell.clone());
            value.map_err(|why| format!("{why} at logical index {at}"))
        });
        let found = elementwise(op, &a, &b, &cell, checked_volume);
        assert_eq!(shown(&found), shown(&expected), "{op:?} {a:?} {b:?}");
        seen[usize::from(found.is_err())] += 1;

        if kinds[0] == kinds[1] && linear_items_alike(&a, &b) {
            let order = random.pick(&[Binary::Less, Binary::LessEqual, Binary::Greater]);
            let test = |a: &Scalar, b: &Scalar| order.test_order(a.order(b));
            let expected = each_cell(&a, &b, |_, a, b| Ok(Scalar::Bool(test(a, b))));
            assert_eq!(shown(&mask(&a, &b, test, checked_volume)), shown(&expected));
        }
        // The same cells as sequences, whose lengths have to agree.
        let list = |value: &Scalar| match value {
            Scalar::Dense { cells, .. } => Scalar::Seq(cells.to_vec().into()),
            number => number.clone(),
        };
        let (left, right) = (list(&a), list(&b));
        let count = |value: &Scalar| match value {
            Scalar::Seq(items) => Some(items.len()),
            _ => None,
        };
        let (m, n) = (count(&left), count(&right));
        let found = elementwise(op, &left, &right, &cell, checked_volume);
        if m.zip(n).is_none_or(|(m, n)| m == n) {
            let vector = |value: &Scalar| match value {
                Scalar::Seq(items) => Scalar::Dense {
                    shape: [items.len()].into(),
                    cells: items.to_vec().into(),
                },
                number => number.clone(),
            };
            let expected = each_cell(&vector(&left), &vector(&right), |at, a, b| {
                let value = op.apply(a.clone(), b.clone(), cell.clone());
                value.map_err(|why| format!("{why} at logical index {at}"))
            });
            let items = |value: Scalar| linear_items(&value).to_vec();
            assert_eq!(
                format!("{:?}", found.map(items)),
                format!("{:?}", expected.map(items)),
            );
        } else {
            assert!(found.unwrap_err().contains("needs equal lengths"));
        }
        // A sum over one kind of number.
        if kinds[0] == cell
            && matches!(a, Scalar::Dense { .. })
            && linear_items_alike(&a, &random.number(&cell, 9))
        {
            let op = random.pick(&[Binary::Add, Binary::Mul]);
            let (found, expected) = (reduce(op, &a, &cell), total(op, &a, &cell));
            match (&found, &expected) {
                (Err(found), Err(at)) if at == "whole" => {
                    assert!(found.contains(" overflow"), "{found}");
                    assert!(!found.contains("index"), "{found}");
                    seen[2] += 1;
                }
                (Err(found), Err(at)) => {
                    assert!(
                        found.ends_with(&format!(" at logical index {at}")),
                        "{found} {at}"
                    );
                    seen[2] += 1;
                }
                _ => assert_eq!(shown(&found), shown(&expected)),
            }
        }
    }
    assert!(
        seen[0] > 5_000 && seen[1] > 5_000 && seen[2] > 500,
        "{seen:?}"
    );
}

/// Whether the cells of both are numbers of one type.
fn linear_items_alike(a: &Scalar, b: &Scalar) -> bool {
    let kind = |value: &Scalar| cells_and_shape(value).0.first().map(std::mem::discriminant);
    kind(a).zip(kind(b)).is_none_or(|(a, b)| a == b)
}
