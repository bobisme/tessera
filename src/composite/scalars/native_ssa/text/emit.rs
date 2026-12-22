use super::*;
use crate::native_ssa::{Edge, Error, Op, Terminator};

// Private ABI operation statuses (runtime/native_cpu/utf8_v1.rs).
const VALID: i64 = 0;
const RANGE: i64 = 1;
const INVALID_UTF8: i64 = 2;
const ALLOCATION: i64 = 3;

pub(in crate::composite::scalars::native_ssa) struct Location<'a> {
    pub(in crate::composite::scalars::native_ssa) source: usize,
    pub(in crate::composite::scalars::native_ssa) destination: usize,
    pub(in crate::composite::scalars::native_ssa) metadata: &'a Metadata,
}

pub(in crate::composite::scalars::native_ssa) fn emit_op(
    op: Operation<'_>,
    lowering: &mut lower::Lowering<'_>,
    builder: &mut Builder<'_>,
    block: &mut BlockId,
    at: Location<'_>,
) -> Result<ValueId, Error> {
    let metadata = at.metadata;
    match op {
        Operation::Elided => unreachable!("elided typed step"),
        Operation::Project | Operation::CountedSplit => Ok(lowering.value(at.source)),
        Operation::TaggedAlias => {
            lowering.set_text_presence(at.destination, lowering.text_presence(at.source));
            Ok(lowering.value(at.source))
        }
        Operation::Call(call) => {
            let mut args = vec![lowering.value(call.source.unwrap_or(at.source))];
            args.extend(
                call.args
                    .into_iter()
                    .flatten()
                    .map(|slot| lowering.value(slot)),
            );
            if let Some(bytes) = call.slice {
                args.push(integer(builder, *block, i64::from(bytes), metadata)?);
            }
            let values = builder.emit(*block, Op::Call(call.callee, args), metadata.clone())?;
            let [value, status] = values.try_into().expect("UTF-8 helper signature");
            check_status(builder, block, status, INVALID_UTF8, call.invalid, metadata)?;
            if let Some(range) = call.range {
                check_status(builder, block, status, RANGE, range, metadata)?;
            }
            if let Some(allocation) = call.allocation {
                check_status(builder, block, status, ALLOCATION, allocation, metadata)?;
                lowering.own_text(value);
            }
            if call.tagged {
                let has_part = code_is(builder, *block, status, VALID, metadata)?;
                lowering.set_text_presence(at.destination, has_part);
            }
            Ok(value)
        }
        Operation::Match { yes, no, ty } => {
            let condition = lowering.text_presence(at.source);
            let yes_entry = builder.block(&[], metadata.clone())?;
            let no_entry = builder.block(&[], metadata.clone())?;
            let join = builder.block(&[ty], metadata.clone())?;
            builder.terminate(
                *block,
                Terminator::Branch(condition, Edge::new(yes_entry, []), Edge::new(no_entry, [])),
                metadata.clone(),
            )?;
            for (entry, [bindings, body]) in [(yes_entry, yes), (no_entry, no)] {
                let entry = lowering.region_steps(builder, entry, bindings.steps.clone())?;
                let end = lowering.region_steps(builder, entry, body.steps.clone())?;
                let value = lowering.value(body.result);
                builder.terminate(
                    end,
                    Terminator::Jump(Edge::new(join, [value])),
                    metadata.clone(),
                )?;
            }
            *block = join;
            Ok(builder.params(join)?[0])
        }
    }
}

#[derive(Clone, Copy)]
pub(in crate::composite::scalars::native_ssa) struct Publication {
    copy: FunctionId,
    pub(in crate::composite::scalars::native_ssa) release: FunctionId,
    invalid: SiteId,
    allocation: SiteId,
}

impl Publication {
    pub(in crate::composite::scalars::native_ssa) fn new(
        module: &mut Module,
        contracts: &mut Contracts,
        metadata: &Metadata,
    ) -> Result<Self, ExecutionFailure> {
        Ok(Self {
            copy: Helper::Copy
                .declare(module, contracts)
                .map_err(invalid_ssa)?,
            release: Helper::Release
                .declare(module, contracts)
                .map_err(invalid_ssa)?,
            invalid: site(
                module,
                metadata.origin,
                FailureClass::Precondition,
                "text result",
                "invalid UTF-8 runtime input",
            )?,
            allocation: site(
                module,
                metadata.origin,
                FailureClass::HostAbort,
                "text result",
                "host allocator refused native text result",
            )?,
        })
    }

    pub(in crate::composite::scalars::native_ssa) fn emit(
        self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        input: ValueId,
        metadata: &Metadata,
    ) -> Result<ValueId, Error> {
        let result = builder.emit(*block, Op::Call(self.copy, vec![input]), metadata.clone())?;
        let [owner, status] = result.try_into().expect("UTF-8 copy signature");
        // Copy always returns an initialized owner handle, including an empty
        // no-op owner after a refusal. Insert cleanup on both failure edges.
        check_status(builder, block, status, INVALID_UTF8, self.invalid, metadata)?;
        check_status(
            builder,
            block,
            status,
            ALLOCATION,
            self.allocation,
            metadata,
        )?;
        Ok(owner)
    }
}

fn integer(
    builder: &mut Builder<'_>,
    block: BlockId,
    value: i64,
    metadata: &Metadata,
) -> Result<ValueId, Error> {
    Ok(builder.emit(block, Op::Const(Constant::I64(value)), metadata.clone())?[0])
}

fn code_is(
    builder: &mut Builder<'_>,
    block: BlockId,
    status: ValueId,
    code: i64,
    metadata: &Metadata,
) -> Result<ValueId, Error> {
    let code = integer(builder, block, code, metadata)?;
    Ok(builder.emit(
        block,
        Op::Compare(Compare::Eq, status, code),
        metadata.clone(),
    )?[0])
}

fn check_status(
    builder: &mut Builder<'_>,
    block: &mut BlockId,
    status: ValueId,
    code: i64,
    site: SiteId,
    metadata: &Metadata,
) -> Result<(), Error> {
    let failed = code_is(builder, *block, status, code, metadata)?;
    lower::guard(builder, block, failed, site, metadata)
}
