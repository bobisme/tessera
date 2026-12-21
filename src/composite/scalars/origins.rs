//! Static scope identities and fresh, unforgeable interpreter witnesses.
use super::{
    Block, Evaluation, Exit, Kind, Plan, Scalar, ScalarEvent, Step,
    keys::Key,
    resources,
    runtime::{Brand, BrandRole, Opaque},
    table_storage::Table,
};
use crate::{ExecutionFailure, FailureClass, modules::Capability};

#[derive(Clone, Copy, Debug)]
pub(crate) enum JoinKind {
    Inner,
    Left,
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum Intrinsic {
    WithRows,
    Project,
    Mask,
    Select,
    Join(JoinKind),
    ZipAligned,
    Values,
    WithParameters,
    State,
    Pair,
    RestoreTenant,
    TenantId,
}

impl Intrinsic {
    pub(crate) fn named(name: &str) -> Option<Self> {
        Some(match name {
            "withRows" => Self::WithRows,
            "project" => Self::Project,
            "mask" => Self::Mask,
            "select" => Self::Select,
            "join" => Self::Join(JoinKind::Inner),
            "leftJoin" => Self::Join(JoinKind::Left),
            "zipAligned" => Self::ZipAligned,
            "values" => Self::Values,
            "withParameters" => Self::WithParameters,
            "state" => Self::State,
            "pairState" => Self::Pair,
            "restoreTenant" => Self::RestoreTenant,
            "tenantId" => Self::TenantId,
            _ => return None,
        })
    }

    pub(crate) fn name(self) -> &'static str {
        self.catalogue_name().strip_prefix("origin.").unwrap()
    }

    pub(crate) fn catalogue_name(self) -> &'static str {
        match self {
            Self::WithRows => "origin.withRows",
            Self::Project => "origin.project",
            Self::Mask => "origin.mask",
            Self::Select => "origin.select",
            Self::Join(JoinKind::Inner) => "origin.join",
            Self::Join(JoinKind::Left) => "origin.leftJoin",
            Self::ZipAligned => "origin.zipAligned",
            Self::Values => "origin.values",
            Self::WithParameters => "origin.withParameters",
            Self::State => "origin.state",
            Self::Pair => "origin.pairState",
            Self::RestoreTenant => "origin.restoreTenant",
            Self::TenantId => "origin.tenantId",
        }
    }

    pub(crate) fn arity(self) -> usize {
        match self {
            Self::Values | Self::TenantId => 1,
            Self::Select | Self::Join(_) => 3,
            _ => 2,
        }
    }

    pub(crate) fn callback(self) -> Option<usize> {
        match self {
            Self::WithRows | Self::WithParameters | Self::RestoreTenant => Some(1),
            Self::Select | Self::Join(_) => Some(2),
            Self::Project | Self::Mask | Self::State => Some(0),
            _ => None,
        }
    }

    pub(crate) fn capability(self) -> Option<Capability> {
        matches!(self, Self::RestoreTenant).then_some(Capability::TenantRestore)
    }
}

#[derive(Clone, Debug)]
pub(crate) enum Op {
    Scope {
        intrinsic: Intrinsic,
        brand: Brand,
        body: Block,
    },
    Mint(BrandRole, Brand),
    Payload(BrandRole),
    Derive(BrandRole, usize),
    Select(usize),
    Join(JoinKind, usize),
    ZipAligned(usize),
    Pair(usize),
}

impl Op {
    pub(super) fn primitive(&self) -> Option<&'static crate::catalogue::Primitive> {
        let intrinsic = match self {
            Self::Scope { intrinsic, .. } => *intrinsic,
            Self::Payload(BrandRole::Rows) => Intrinsic::Values,
            Self::Payload(BrandRole::Tenant) => Intrinsic::TenantId,
            Self::Derive(BrandRole::Rows, _) => Intrinsic::Project,
            Self::Derive(BrandRole::Mask, _) => Intrinsic::Mask,
            Self::Derive(BrandRole::State, _) => Intrinsic::State,
            Self::ZipAligned(_) => Intrinsic::ZipAligned,
            Self::Pair(_) => Intrinsic::Pair,
            _ => return None,
        };
        crate::catalogue::find(intrinsic.catalogue_name()).next()
    }

    pub(super) fn name(&self) -> &'static str {
        match self {
            Self::Scope { intrinsic, .. } => intrinsic.name(),
            Self::Mint(..) => "origin.mint",
            Self::Payload(BrandRole::Tenant) => "tenantId",
            Self::Payload(_) => "origin.values",
            Self::Derive(BrandRole::Rows, _) => "project",
            Self::Derive(BrandRole::Mask, _) => "mask",
            Self::Derive(..) => "state",
            Self::Select(_) => "select",
            Self::Join(kind, _) => Intrinsic::Join(*kind).name(),
            Self::ZipAligned(_) => "zipAligned",
            Self::Pair(_) => "pairState",
        }
    }

    pub(super) fn operand(&self) -> Option<usize> {
        match self {
            Self::Scope { body, .. } => Some(body.result),
            Self::Derive(_, id)
            | Self::Select(id)
            | Self::Join(_, id)
            | Self::ZipAligned(id)
            | Self::Pair(id) => Some(*id),
            _ => None,
        }
    }

    pub(super) fn capability(&self) -> Option<Capability> {
        match self {
            Self::Scope { intrinsic, .. } => intrinsic.capability(),
            _ => None,
        }
    }

    pub(super) fn kind(&self, src: &Kind, slots: &[Kind]) -> Result<Kind, String> {
        Ok(match self {
            Self::Scope { brand, body, .. } => {
                let result = &slots[body.result];
                if result.contains_brand(Some(brand)) {
                    return Err(format!(
                        "scoped origin from {brand} cannot escape {}",
                        self.name()
                    ));
                }
                if self.capability().is_some() {
                    Kind::result(result.clone(), Kind::IoError)
                } else {
                    result.clone()
                }
            }
            Self::Mint(role, brand) => {
                let inner = match (role, src) {
                    (BrandRole::Rows | BrandRole::Parameters, Kind::Seq(_))
                    | (BrandRole::Tenant, Kind::String) => src.clone(),
                    (BrandRole::Rows | BrandRole::Parameters, Kind::Dense(item, shape))
                        if shape.len() == 1 =>
                    {
                        Kind::Seq(item.clone())
                    }
                    _ => return Err(format!("cannot introduce a {role:?} origin for {src}")),
                };
                Kind::Branded(*role, brand.clone(), inner.into())
            }
            Self::Payload(role) => branded(src, *role)?.1.clone(),
            Self::Derive(role, parent) => {
                let parent_role = match role {
                    BrandRole::Rows | BrandRole::Mask => BrandRole::Rows,
                    BrandRole::State => BrandRole::Parameters,
                    _ => unreachable!("only rows, masks and state derive an origin"),
                };
                let (brand, _) = branded(&slots[*parent], parent_role)?;
                if *role == BrandRole::Mask && *src != Kind::seq(Kind::Bool) {
                    return Err(format!("mask callback must return Bool, got {src}"));
                }
                Kind::Branded(*role, brand.clone(), src.clone().into())
            }
            Self::Select(mask) => {
                let (rows_origin, rows) = branded(src, BrandRole::Rows)?;
                let (mask_origin, _) = branded(&slots[*mask], BrandRole::Mask)?;
                require_same("rows", rows_origin, "mask", mask_origin)?;
                rows.clone()
            }
            Self::Join(kind, right) => {
                let (left_key, left_value) = keyed_row(src)?;
                let (right_key, right_value) = keyed_row(&slots[*right])?;
                let key = left_key.common(&right_key).ok_or_else(|| {
                    format!("join expects the same key type, got {left_key} and {right_key}")
                })?;
                key.require_hashable()?;
                let right_value = match kind {
                    JoinKind::Inner => right_value,
                    JoinKind::Left => Kind::Option(right_value.into()),
                };
                Kind::seq(Kind::Tuple([key, left_value, right_value].into()))
            }
            Self::ZipAligned(right) => {
                let (a, left) = branded(src, BrandRole::Rows)?;
                let (b, right) = branded(&slots[*right], BrandRole::Rows)?;
                require_same("left rows", a, "right rows", b)?;
                Kind::seq(Kind::Tuple(
                    [left.element().unwrap(), right.element().unwrap()].into(),
                ))
            }
            Self::Pair(state) => {
                let (params_origin, params) = branded(src, BrandRole::Parameters)?;
                let (state_origin, state) = branded(&slots[*state], BrandRole::State)?;
                require_same("parameters", params_origin, "optimizer state", state_origin)?;
                Kind::seq(Kind::Tuple(
                    [params.element().unwrap(), state.element().unwrap()].into(),
                ))
            }
        })
    }
}

fn keyed_row(kind: &Kind) -> Result<(Kind, Kind), String> {
    let (_, rows) = branded(kind, BrandRole::Rows)?;
    if let Some(Kind::Tuple(items)) = rows.element()
        && let [key, item] = items.as_ref()
    {
        return Ok((key.clone(), item.clone()));
    }
    Err(format!("join expects rows of (key, value), got {rows}"))
}

pub(super) const DENSE_INDEX_BYTES: usize = 1024 * 1024;

pub(super) fn dense_domain(right: &Kind) -> Option<(i64, usize)> {
    let (Kind::Int(Some((min, max))), _) = keyed_row(right).ok()? else {
        return None;
    };
    let width = usize::try_from(i128::from(max) - i128::from(min) + 1).ok()?;
    (width < DENSE_INDEX_BYTES / size_of::<usize>()).then_some((min, width))
}

struct DenseIndex {
    min: i64,
    offsets: Vec<usize>,
    rows: Vec<usize>,
}

impl DenseIndex {
    fn bucket(key: &Scalar, min: i64) -> Option<usize> {
        let Scalar::Int(key) = key else {
            unreachable!("checked integer join key");
        };
        usize::try_from(i128::from(*key) - i128::from(min)).ok()
    }

    fn build(min: i64, width: usize, right: &[Scalar]) -> Option<Self> {
        let entries = (width + 1).checked_add(right.len())?;
        if entries > DENSE_INDEX_BYTES / size_of::<usize>()
            || width > right.len().saturating_mul(4).max(64)
        {
            return None;
        }
        let mut offsets = Vec::new();
        offsets.try_reserve_exact(width + 1).ok()?;
        offsets.resize(width + 1, 0);
        let mut rows = Vec::new();
        rows.try_reserve_exact(right.len()).ok()?;
        rows.resize(right.len(), 0);
        for row in right {
            let bucket = Self::bucket(row.field(0), min)?;
            *offsets.get_mut(bucket).filter(|_| bucket < width)? += 1;
        }
        let mut end = 0;
        for count in &mut offsets {
            end += *count;
            *count = end;
        }
        // Scatter backwards from the bucket ends to keep right-row order.
        for (position, row) in right.iter().enumerate().rev() {
            let bucket = Self::bucket(row.field(0), min).expect("counted domain");
            offsets[bucket] -= 1;
            rows[offsets[bucket]] = position;
        }
        Some(Self { min, offsets, rows })
    }

    fn get(&self, key: &Scalar) -> &[usize] {
        if let Some(bucket) = Self::bucket(key, self.min)
            && bucket < self.offsets.len() - 1
        {
            &self.rows[self.offsets[bucket]..self.offsets[bucket + 1]]
        } else {
            &[]
        }
    }
}

fn branded(kind: &Kind, expected: BrandRole) -> Result<(&Brand, &Kind), String> {
    match kind {
        Kind::Branded(role, brand, inner) if *role == expected => Ok((brand, inner)),
        _ => Err(format!("expected scoped {expected:?}, got {kind}")),
    }
}

fn require_same(left: &str, a: &Brand, right: &str, b: &Brand) -> Result<(), String> {
    if a == b {
        Ok(())
    } else {
        Err(format!(
            "origin mismatch: {left} from {a}; {right} from {b}"
        ))
    }
}

impl Kind {
    pub(super) fn contains_brand(&self, target: Option<&Brand>) -> bool {
        let contains = |kind: &Self| kind.contains_brand(target);
        match self {
            Self::Branded(_, brand, inner) => target.is_none_or(|b| b == brand) || contains(inner),
            Self::Seq(inner)
            | Self::Set(inner)
            | Self::Dense(inner, _)
            | Self::Option(inner)
            | Self::Secret(inner)
            | Self::Transition(inner)
            | Self::Task(inner)
            | Self::Sender(inner)
            | Self::Receiver(inner) => contains(inner),
            Self::Map(a, b) | Self::Result(a, b) | Self::Stream(a, b) => contains(a) || contains(b),
            Self::Tuple(items) | Self::Applied(_, items) => items.iter().any(contains),
            Self::Record(fields) => fields.iter().any(|(_, field)| contains(field)),
            _ => false,
        }
    }
}

fn payload(value: &Scalar) -> (&Opaque<()>, &Scalar) {
    let Scalar::Branded(witness, payload) = value else {
        unreachable!("checked branded operand");
    };
    (witness, payload)
}

fn aligned<'a>(
    left: &'a Scalar,
    right: &'a Scalar,
) -> Result<(&'a [Scalar], &'a [Scalar]), String> {
    let (a, left) = payload(left);
    let (b, right) = payload(right);
    if a != b {
        return Err("origin mismatch between runtime witnesses".into());
    }
    let (Scalar::Seq(left), Scalar::Seq(right)) = (left, right) else {
        unreachable!("checked aligned sequences");
    };
    if left.len() != right.len() {
        return Err("aligned sequences disagree on length".into());
    }
    Ok((left, right))
}

impl Plan {
    pub(super) fn validate_origin(
        step: &Step,
        run: &mut Evaluation<'_, '_, '_>,
    ) -> Result<(), crate::modules::ProviderError> {
        let Scalar::String(id) = &run.values[step.src] else {
            unreachable!("checked tenant identifier");
        };
        run.provider
            .as_deref_mut()
            .expect("explicit provider")
            .validate_tenant(id)
    }

    pub(super) fn eval_origin<const RECORD: bool>(
        &self,
        op: &Op,
        step: &Step,
        run: &mut Evaluation<'_, '_, '_>,
        record: &mut impl FnMut(ScalarEvent),
    ) -> Result<Scalar, Exit> {
        let source = &run.values[step.src];
        let fail = |message| {
            resources::at(
                step,
                op.name(),
                ExecutionFailure::new(FailureClass::Precondition, op.name(), message),
            )
        };
        Ok(match op {
            Op::Scope { body, .. } => {
                let restore = op.capability().is_some();
                if restore && let Err(error) = Self::validate_origin(step, run) {
                    return resources::provider_error(step, op.name(), error);
                }
                self.evaluate_steps::<RECORD>(body.steps.clone(), run, record)?;
                let result = run.values[body.result].clone();
                if restore { Scalar::ok(result) } else { result }
            }
            Op::Mint(..) => {
                let value = match source {
                    Scalar::Dense { cells, .. } => Scalar::Seq(cells.clone()),
                    value => value.clone(),
                };
                Scalar::Branded(Opaque::new(()), value.into())
            }
            Op::Payload(_) => payload(source).1.clone(),
            Op::Derive(_, parent) => Scalar::Branded(
                payload(&run.values[*parent]).0.clone(),
                source.clone().into(),
            ),
            Op::Select(mask) => {
                let (rows, mask) = aligned(source, &run.values[*mask]).map_err(fail)?;
                Scalar::Seq(
                    rows.iter()
                        .zip(mask)
                        .filter(|(_, keep)| keep.boolean())
                        .map(|(row, _)| row.clone())
                        .collect(),
                )
            }
            Op::Join(kind, right) => {
                let optimize = self.data_optimizations::<RECORD>(run);
                let domain = optimize
                    .then(|| dense_domain(&self.slots[*right]))
                    .flatten();
                let (Scalar::Seq(left), Scalar::Seq(right)) =
                    (payload(source).1, payload(&run.values[*right]).1)
                else {
                    unreachable!("checked join inputs");
                };
                let left_join = matches!(kind, JoinKind::Left);
                if optimize && (left.is_empty() || (!left_join && right.is_empty())) {
                    return Ok(Scalar::Seq([].into()));
                }
                let dense = domain
                    .filter(|_| !right.is_empty())
                    .and_then(|(min, width)| DenseIndex::build(min, width, right));
                let mut index = Table::<Vec<&Scalar>>::default();
                if dense.is_none() {
                    for row in right.iter() {
                        let key = Key::try_from(row.field(0)).expect("checked hashable key");
                        index.get_or_insert(key, Vec::new()).push(row.field(1));
                    }
                }
                let mut joined = Vec::new();
                for row in left.iter() {
                    let (positions, matches) = if let Some(dense) = &dense {
                        (dense.get(row.field(0)), &[][..])
                    } else {
                        let key = Key::try_from(row.field(0)).expect("checked hashable key");
                        (
                            &[][..],
                            index.get(&key).map(Vec::as_slice).unwrap_or_default(),
                        )
                    };
                    let count = positions.len() + matches.len();
                    let missing = left_join && count == 0;
                    joined
                        .try_reserve(count + usize::from(missing))
                        .map_err(|_| {
                            resources::at(
                                step,
                                op.name(),
                                ExecutionFailure::new(
                                    FailureClass::ResourceLimit,
                                    op.name(),
                                    "cannot allocate joined rows",
                                ),
                            )
                        })?;
                    let tuple = |value| {
                        Scalar::Tuple([row.field(0).clone(), row.field(1).clone(), value].into())
                    };
                    for value in matches
                        .iter()
                        .copied()
                        .chain(positions.iter().map(|&p| right[p].field(1)))
                    {
                        let value = if left_join {
                            Scalar::Option(Some(value.clone().into()))
                        } else {
                            value.clone()
                        };
                        joined.push(tuple(value));
                    }
                    if missing {
                        joined.push(tuple(Scalar::Option(None)));
                    }
                }
                Scalar::Seq(joined.into())
            }
            Op::Pair(state) | Op::ZipAligned(state) => {
                let (params, state) = aligned(source, &run.values[*state]).map_err(fail)?;
                Scalar::Seq(
                    params
                        .iter()
                        .zip(state)
                        .map(|(param, item)| Scalar::Tuple([param.clone(), item.clone()].into()))
                        .collect(),
                )
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alignment_requires_the_same_live_witness_even_for_equal_lengths() {
        let rows = Scalar::Seq(vec![Scalar::Int(1)].into());
        let mask = Scalar::Seq(vec![Scalar::Bool(true)].into());
        let witness = Opaque::new(());
        let rows = Scalar::Branded(witness.clone(), rows.into());
        let foreign = Scalar::Branded(Opaque::new(()), mask.clone().into());
        let local = Scalar::Branded(witness, mask.into());

        assert_eq!(
            aligned(&rows, &foreign).unwrap_err(),
            "origin mismatch between runtime witnesses"
        );
        assert!(aligned(&rows, &local).is_ok());
    }

    #[test]
    fn dense_index_checks_density_and_combined_buffer_budget_before_building() {
        assert!(DenseIndex::build(0, 65, &[Scalar::Unit]).is_none());
        let too_many_rows = vec![Scalar::Unit; DENSE_INDEX_BYTES / size_of::<usize>()];
        assert!(DenseIndex::build(0, 1, &too_many_rows).is_none());
    }
}
