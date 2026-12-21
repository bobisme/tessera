use super::{Actual, Operand, Parser};
use crate::{
    SourceSpan,
    composite::scalars::{
        Brand, BrandRole, ScalarOp,
        origins::{Intrinsic, Op},
    },
};

impl Parser<'_> {
    pub(super) fn origin_call(
        &mut self,
        intrinsic: Intrinsic,
        args: Vec<Actual>,
        site: SourceSpan,
        start: usize,
    ) -> Result<Operand, String> {
        let mut value = |index: usize| self.scalar_value(args[index].0, &args[index].1);
        let (input, role) = match intrinsic {
            Intrinsic::Values | Intrinsic::TenantId => {
                let input = value(0)?;
                let role = if matches!(intrinsic, Intrinsic::Values) {
                    BrandRole::Rows
                } else {
                    BrandRole::Tenant
                };
                return self.scalar(input, ScalarOp::Origin(Op::Payload(role)), site);
            }
            Intrinsic::Pair | Intrinsic::ZipAligned => {
                let (input, op) = if matches!(intrinsic, Intrinsic::Pair) {
                    let state = value(0)?.slot(site.line)?;
                    (value(1)?, Op::Pair(state))
                } else {
                    let left = value(0)?;
                    (left, Op::ZipAligned(value(1)?.slot(site.line)?))
                };
                return self.scalar(input, ScalarOp::Origin(op), site);
            }
            Intrinsic::Project | Intrinsic::Mask | Intrinsic::State => {
                let parent = value(1)?;
                let role = match intrinsic {
                    Intrinsic::Project => BrandRole::Rows,
                    Intrinsic::Mask => BrandRole::Mask,
                    _ => BrandRole::State,
                };
                let parent_role = if role == BrandRole::State {
                    BrandRole::Parameters
                } else {
                    BrandRole::Rows
                };
                let input = self.scalar(
                    parent,
                    ScalarOp::Origin(Op::Payload(parent_role)),
                    site.clone(),
                )?;
                let mut item = 0;
                let (callback, callback_site) = &args[0];
                let body = self.lazy_block(|p| {
                    let arg = p.scalar(input, ScalarOp::MapItem, site.clone())?;
                    item = arg.slot(site.line)?;
                    p.invoke_sum_callback(*callback, &[arg], start, callback_site.clone())
                })?;
                let mapped = self.scalar(
                    input,
                    ScalarOp::Map {
                        item,
                        body,
                        parallel: false,
                    },
                    site.clone(),
                )?;
                return self.scalar(
                    mapped,
                    ScalarOp::Origin(Op::Derive(role, parent.slot(site.line)?)),
                    site,
                );
            }
            Intrinsic::Select => {
                let mask = value(0)?.slot(site.line)?;
                let rows = value(1)?;
                let selected =
                    self.scalar(rows, ScalarOp::Origin(Op::Select(mask)), site.clone())?;
                (selected, BrandRole::Rows)
            }
            Intrinsic::Join(kind) => {
                let left = value(0)?;
                let right = value(1)?.slot(site.line)?;
                let joined =
                    self.scalar(left, ScalarOp::Origin(Op::Join(kind, right)), site.clone())?;
                (joined, BrandRole::Rows)
            }
            Intrinsic::WithRows => (value(0)?, BrandRole::Rows),
            Intrinsic::WithParameters => (value(0)?, BrandRole::Parameters),
            Intrinsic::RestoreTenant => (value(0)?, BrandRole::Tenant),
        };
        let (callback, callback_site) = &args[intrinsic.callback().expect("scoped callback")];
        let declaration = self
            .linked_types
            .and_then(|types| types.origin_sites.get(&site.line))
            .unwrap_or(&site);
        let brand = Brand {
            scope: self.scope_parents.len(),
            file: declaration.file.clone(),
            line: declaration.line,
        };
        let body = self.lazy_block(|p| {
            let arg = p.scalar(
                input,
                ScalarOp::Origin(Op::Mint(role, brand.clone())),
                site.clone(),
            )?;
            p.invoke_sum_callback(*callback, &[arg], start, callback_site.clone())
        })?;
        self.scalar(
            input,
            ScalarOp::Origin(Op::Scope {
                intrinsic,
                brand,
                body,
            }),
            site,
        )
    }
}
