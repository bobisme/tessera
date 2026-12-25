//! Local typing rules shared by construction and whole-module verification.
use super::*;

pub(super) fn types(types: impl Iterator<Item = Type>, at: Location) -> Result<(), Error> {
    if types
        .into_iter()
        .any(|ty| matches!(ty, Type::Scalar(Scalar::Utf8 | Scalar::Rows | Scalar::Byte)))
    {
        return Err(at.error(Problem::TextScalar));
    }
    Ok(())
}

pub(super) struct Check<'a, F> {
    pub(super) module: &'a Module,
    pub(super) body: &'a Body,
    pub(super) location: Location,
    pub(super) use_value: F,
}

impl<F: Fn(ValueId) -> Result<(), Error>> Check<'_, F> {
    pub(super) fn error(&self, problem: Problem) -> Error {
        self.location.error(problem)
    }

    fn function(&self) -> FunctionId {
        self.location
            .function
            .expect("local check needs a function")
    }

    fn signature(&self) -> &Signature {
        &self.module.functions[self.function().0].signature
    }

    pub(super) fn declared_type(&self, value: ValueId) -> Result<Type, Error> {
        self.body
            .value_types
            .get(value.1)
            .copied()
            .filter(|_| value.0 == self.function())
            .ok_or_else(|| self.error(Problem::MissingValue(value)))
    }

    fn ty(&self, value: ValueId) -> Result<Type, Error> {
        let ty = self.declared_type(value)?;
        (self.use_value)(value)?;
        Ok(ty)
    }

    fn expect_type(&self, value: ValueId, actual: Type, expected: Type) -> Result<(), Error> {
        if actual == expected {
            Ok(())
        } else {
            Err(self.error(Problem::Type {
                value,
                expected,
                actual,
            }))
        }
    }

    fn expect(&self, value: ValueId, ty: Type) -> Result<(), Error> {
        self.expect_type(value, self.ty(value)?, ty)
    }

    fn float(&self, value: ValueId) -> Result<Type, Error> {
        let ty = self.ty(value)?;
        if matches!(ty, Type::F32 | Type::F64) {
            Ok(ty)
        } else {
            Err(self.error(Problem::ExpectedNumeric(value)))
        }
    }

    pub(super) fn arity(
        &self,
        role: &'static str,
        actual: usize,
        expected: usize,
    ) -> Result<(), Error> {
        if actual == expected {
            Ok(())
        } else {
            Err(self.error(Problem::Arity {
                role,
                expected,
                actual,
            }))
        }
    }

    fn arguments(
        &self,
        role: &'static str,
        values: &[ValueId],
        types: &[Type],
    ) -> Result<(), Error> {
        self.arity(role, values.len(), types.len())?;
        for (&value, &ty) in values.iter().zip(types) {
            self.expect(value, ty)?;
        }
        Ok(())
    }

    pub(super) fn definitions(
        &self,
        role: &'static str,
        values: &[ValueId],
        types: &[Type],
    ) -> Result<(), Error> {
        self.arity(role, values.len(), types.len())?;
        for (&value, &ty) in values.iter().zip(types) {
            self.expect_type(value, self.declared_type(value)?, ty)?;
        }
        Ok(())
    }

    fn element(&self, buffer: ValueId) -> Result<Type, Error> {
        match self.ty(buffer)? {
            Type::TEXT | Type::ROWS => Err(self.error(Problem::TextScalar)),
            Type::Buffer(element) => Ok(Type::Scalar(element)),
            _ => Err(self.error(Problem::ExpectedBuffer(buffer))),
        }
    }

    fn effect(&self, effect: Effect) -> Result<(), Error> {
        if self.signature().effects.contains(&effect) {
            Ok(())
        } else {
            Err(self.error(Problem::UndeclaredEffect(effect)))
        }
    }

    pub(super) fn operation(&self, op: &Op) -> Result<Vec<Type>, Error> {
        if let Some(effect) = op.memory_effect() {
            self.effect(effect)?;
        }
        Ok(match op {
            Op::Const(constant) => {
                let finite = match constant {
                    Constant::F32(bits) => f32::from_bits(*bits).is_finite(),
                    Constant::F64(bits) => f64::from_bits(*bits).is_finite(),
                    _ => true,
                };
                if !finite {
                    return Err(self.error(Problem::NonFiniteConstant));
                }
                vec![constant.ty()]
            }
            Op::Padding(scalar) => {
                if matches!(scalar, Scalar::Utf8 | Scalar::Rows | Scalar::Byte) {
                    return Err(self.error(Problem::TextScalar));
                }
                vec![Type::Scalar(*scalar)]
            }
            Op::EmptyText => vec![Type::TEXT],
            Op::EmptySpan => vec![super::sequence::BUFFER],
            Op::EmptyRows => vec![Type::ROWS],
            Op::EmptyOwner(ty) => {
                if !matches!(
                    *ty,
                    Type::TEXT | Type::ROWS | Type::BYTES | super::sequence::BUFFER
                ) {
                    return Err(self.error(Problem::TextScalar));
                }
                vec![*ty]
            }
            Op::EmptyBytes | Op::Bytes(_) => vec![Type::BYTES],
            Op::Text(_) => vec![Type::TEXT],
            Op::Checked(_, lhs, rhs) => {
                let ty = self.ty(*lhs)?;
                if !ty.numeric() {
                    return Err(self.error(Problem::ExpectedNumeric(*lhs)));
                }
                self.expect(*rhs, ty)?;
                vec![ty, Type::BOOL]
            }
            Op::CheckedHypot(lhs, rhs) => {
                self.expect(*lhs, Type::F64)?;
                self.expect(*rhs, Type::F64)?;
                vec![Type::F64, Type::BOOL]
            }
            Op::SignBit(value) => {
                self.float(*value)?;
                vec![Type::BOOL]
            }
            Op::CheckedExp(value) | Op::CheckedSqrt(value) => {
                vec![self.float(*value)?, Type::BOOL]
            }
            Op::CheckedLog(value) => {
                self.expect(*value, Type::F32)?;
                vec![Type::F32, Type::BOOL]
            }
            Op::CheckedFloatToI64(value) => {
                self.float(*value)?;
                vec![Type::I64, Type::BOOL]
            }
            Op::I64ToF64(value) => {
                self.expect(*value, Type::I64)?;
                vec![Type::F64]
            }
            Op::I64ToF32(value) => {
                self.expect(*value, Type::I64)?;
                vec![Type::F32]
            }
            Op::F32ToF64(value) => {
                self.expect(*value, Type::F32)?;
                vec![Type::F64]
            }
            Op::CheckedF64ToF32(value) => {
                self.expect(*value, Type::F64)?;
                vec![Type::F32, Type::BOOL]
            }
            Op::WrapAdd(lhs, rhs) | Op::WrapSub(lhs, rhs) | Op::WrapMul(lhs, rhs) => {
                self.expect(*lhs, Type::I64)?;
                self.expect(*rhs, Type::I64)?;
                vec![Type::I64]
            }
            Op::Compare(cmp, lhs, rhs) => {
                let ty = self.ty(*lhs)?;
                if !(ty.numeric() || ty == Type::BOOL && matches!(cmp, Compare::Eq | Compare::Ne)) {
                    return Err(self.error(Problem::ExpectedComparable(*lhs)));
                }
                self.expect(*rhs, ty)?;
                vec![Type::BOOL]
            }
            Op::Select(cond, yes, no) => {
                self.expect(*cond, Type::BOOL)?;
                let ty = self.ty(*yes)?;
                self.expect(*no, ty)?;
                vec![ty]
            }
            Op::Len(buffer) => {
                if ![Type::ROWS, Type::TEXT].contains(&self.ty(*buffer)?) {
                    self.element(*buffer)?;
                }
                vec![Type::I64]
            }
            Op::Load(buffer, index) => {
                let ty = self.element(*buffer)?;
                self.expect(*index, Type::I64)?;
                vec![ty, Type::BOOL]
            }
            Op::Store(buffer, index, value) => {
                let ty = self.element(*buffer)?;
                self.expect(*index, Type::I64)?;
                self.expect(*value, ty)?;
                vec![Type::BOOL]
            }
            Op::Call(id, args) => {
                let callee = self.callee(*id)?;
                if callee.signature.can_fail {
                    return Err(self.error(Problem::FallibleCall(*id)));
                }
                self.call_arguments(&callee.signature, args)?;
                callee.signature.results.clone()
            }
        })
    }

    fn callee(&self, id: FunctionId) -> Result<&Function, Error> {
        self.module
            .functions
            .get(id.0)
            .ok_or_else(|| self.error(Problem::MissingFunction(id)))
    }

    fn failure(&self, site: SiteId, lanes: &[ValueId]) -> Result<(), Error> {
        let Some(declared) = self.module.failure_sites.get(site.0) else {
            return Err(self.error(Problem::MissingSite(site)));
        };
        if !self.signature().can_fail {
            return Err(self.error(Problem::UndeclaredFailure));
        }
        let agree = match declared.holes() {
            0 => lanes.len() <= 2,
            holes => lanes.len() == holes,
        };
        if !agree {
            return Err(self.error(Problem::FailureLanes(site)));
        }
        for &lane in lanes {
            self.expect(lane, Type::I64)?;
        }
        Ok(())
    }

    fn call_arguments(&self, signature: &Signature, args: &[ValueId]) -> Result<(), Error> {
        for &effect in &signature.effects {
            self.effect(effect)?;
        }
        self.arguments("call arguments", args, &signature.params)
    }

    pub(super) fn terminator(&self, term: &Terminator) -> Result<(), Error> {
        match term {
            Terminator::Jump(_) => {}
            Terminator::Branch(cond, _, _) => self.expect(*cond, Type::BOOL)?,
            Terminator::TryCall {
                callee,
                args,
                success,
                cleanup: _,
                sites,
            } => {
                if let Some(sites) = sites {
                    let last = sites.source().end.max(sites.target().end);
                    if sites.count == 0 || last > self.module.failure_sites.len() {
                        return Err(self.error(Problem::MissingSite(sites.to)));
                    }
                }
                let target = self.callee(*callee)?;
                if !self.signature().can_fail {
                    return Err(self.error(Problem::UndeclaredFailure));
                }
                self.call_arguments(&target.signature, args)?;
                let params = &self.target(*success)?.params;
                self.definitions("call success parameters", params, &target.signature.results)?;
            }
            Terminator::Return(values) => {
                self.arguments("return", values, &self.signature().results)?;
            }
            Terminator::Fail { .. } | Terminator::FailLanes { .. } | Terminator::Unwind { .. } => {
                let (site, lanes) = term.failure().expect("a failure");
                self.failure(site, lanes)?;
            }
            Terminator::Resume if !self.signature().can_fail => {
                return Err(self.error(Problem::UndeclaredFailure));
            }
            Terminator::Resume => {}
        }
        for edge in term.edges() {
            self.edge_shape(edge)?;
            let params = &self.body.blocks[edge.target.1].params;
            for (&arg, &param) in edge.args.iter().zip(params) {
                self.expect(arg, self.declared_type(param)?)?;
            }
        }
        Ok(())
    }

    pub(super) fn edge_shape(&self, edge: &Edge) -> Result<(), Error> {
        let target = self.target(edge.target)?;
        self.arity("edge arguments", edge.args.len(), target.params.len())
    }

    pub(super) fn target(&self, id: BlockId) -> Result<&Block, Error> {
        let target = self
            .body
            .blocks
            .get(id.1)
            .filter(|_| id.0 == self.function())
            .ok_or_else(|| self.error(Problem::MissingBlock(id)))?;
        if id.1 == 0 {
            return Err(self.error(Problem::EntryPredecessor));
        }
        Ok(target)
    }
}

pub(super) fn origin(
    module: &Module,
    id: Option<OriginId>,
    location: Location,
) -> Result<(), Error> {
    if let Some(id) = id
        && module.origins.get(id.0).is_none()
    {
        return Err(location.error(Problem::MissingOrigin(id)));
    }
    Ok(())
}
