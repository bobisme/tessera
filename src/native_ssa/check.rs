//! Local typing rules shared by construction and whole-module verification.
use super::*;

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
            Op::Checked(_, lhs, rhs) => {
                let ty = self.ty(*lhs)?;
                if !ty.numeric() {
                    return Err(self.error(Problem::ExpectedNumeric(*lhs)));
                }
                self.expect(*rhs, ty)?;
                vec![ty, Type::BOOL]
            }
            Op::I64ToF64(value) => {
                self.expect(*value, Type::I64)?;
                vec![Type::F64]
            }
            Op::WrapAdd(lhs, rhs) => {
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
                self.element(*buffer)?;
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
            Op::Call(callee, args) => {
                let callee_signature = &self
                    .module
                    .functions
                    .get(callee.0)
                    .ok_or_else(|| self.error(Problem::MissingFunction(*callee)))?
                    .signature;
                if callee_signature.can_fail {
                    return Err(self.error(Problem::FallibleCall(*callee)));
                }
                for &effect in &callee_signature.effects {
                    self.effect(effect)?;
                }
                self.arguments("call arguments", args, &callee_signature.params)?;
                callee_signature.results.clone()
            }
        })
    }

    pub(super) fn terminator(&self, term: &Terminator) -> Result<(), Error> {
        match term {
            Terminator::Jump(_) => {}
            Terminator::Branch(cond, _, _) => self.expect(*cond, Type::BOOL)?,
            Terminator::Return(values) => {
                self.arguments("return", values, &self.signature().results)?;
            }
            Terminator::Fail { site, lane } => {
                if self.module.failure_sites.get(site.0).is_none() {
                    return Err(self.error(Problem::MissingSite(*site)));
                }
                if !self.signature().can_fail {
                    return Err(self.error(Problem::UndeclaredFailure));
                }
                if let Some(lane) = lane {
                    self.expect(*lane, Type::I64)?;
                }
            }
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
        let target = self
            .body
            .blocks
            .get(edge.target.1)
            .filter(|_| edge.target.0 == self.function())
            .ok_or_else(|| self.error(Problem::MissingBlock(edge.target)))?;
        if edge.target.1 == 0 {
            return Err(self.error(Problem::EntryPredecessor));
        }
        self.arity("edge arguments", edge.args.len(), target.params.len())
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
