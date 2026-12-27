//! Static scope identities and fresh, unforgeable interpreter witnesses.
use super::{
    Block, Evaluation, Exit, Kind, Plan, Scalar, ScalarEvent, Step, origin_runtime, resources,
    runtime::{Brand, BrandRole},
};
use crate::{ExecutionFailure, FailureClass, modules::Capability};
pub(super) use origin_runtime::DENSE_INDEX_BYTES;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum JoinKind {
    Inner,
    Left,
}

#[derive(Clone, Copy, Debug, PartialEq)]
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

    pub(crate) fn native_supported(self) -> bool {
        matches!(
            self,
            Self::WithRows
                | Self::Project
                | Self::Mask
                | Self::Select
                | Self::Join(_)
                | Self::ZipAligned
                | Self::Values
        )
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
    pub(super) fn native_supported(&self) -> bool {
        match self {
            Self::Scope { intrinsic, .. } => intrinsic.native_supported(),
            Self::Mint(BrandRole::Rows, _)
            | Self::Payload(BrandRole::Rows)
            | Self::Derive(BrandRole::Rows | BrandRole::Mask, _)
            | Self::Select(_)
            | Self::Join(..)
            | Self::ZipAligned(_) => true,
            _ => false,
        }
    }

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

pub(super) fn dense_domain(right: &Kind) -> Option<(i64, usize)> {
    let (Kind::Int(Some((min, max))), _) = keyed_row(right).ok()? else {
        return None;
    };
    let width = usize::try_from(i128::from(max) - i128::from(min) + 1).ok()?;
    (width < DENSE_INDEX_BYTES / size_of::<usize>()).then_some((min, width))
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
            | Self::Task(inner)
            | Self::Sender(inner)
            | Self::Receiver(inner) => contains(inner),
            Self::Map(a, b) | Self::Result(a, b) | Self::Stream(a, b) | Self::Transition(a, b) => contains(a) || contains(b),
            Self::Tuple(items) | Self::Applied(_, items) => items.iter().any(contains),
            Self::Record(fields) => fields.iter().any(|(_, field)| contains(field)),
            _ => false,
        }
    }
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
            Op::Mint(..) => origin_runtime::mint(source),
            Op::Payload(_) => origin_runtime::payload(source).clone(),
            Op::Derive(_, parent) => origin_runtime::derive(source, &run.values[*parent]),
            Op::Select(mask) => origin_runtime::select(source, &run.values[*mask]).map_err(fail)?,
            Op::Join(kind, right) => {
                let optimize = self.data_optimizations(run);
                let domain = optimize
                    .then(|| dense_domain(&self.slots[*right]))
                    .flatten();
                origin_runtime::join(
                    source,
                    &run.values[*right],
                    matches!(kind, JoinKind::Left),
                    optimize,
                    domain,
                )
                .map_err(|message| {
                    resources::at(
                        step,
                        op.name(),
                        ExecutionFailure::new(FailureClass::ResourceLimit, op.name(), message),
                    )
                })?
            }
            Op::Pair(state) | Op::ZipAligned(state) => {
                origin_runtime::zip(source, &run.values[*state]).map_err(fail)?
            }
        })
    }
}

super::stored::stored! {
    enum Op {
        Scope { intrinsic, brand, body }, Mint(role, brand), Payload(role), Derive(role, slot),
        Select(slot), Join(kind, slot), ZipAligned(slot),
    } refused { Pair: "parameters of std.origin" }
}
super::stored::stored! { enum JoinKind { Inner, Left } }
super::stored::stored! {
    enum Intrinsic {
        WithRows, Project, Mask, Select, Join(kind), ZipAligned, Values, RestoreTenant, TenantId,
    } refused { WithParameters: "parameters of std.origin", State: "parameters of std.origin", Pair: "parameters of std.origin" }
}
