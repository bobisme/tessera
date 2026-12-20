use super::{Actual, Operand, Parser, Product};
use crate::{
    SourceSpan,
    composite::scalars::{ScalarOp, StreamOp},
    modules::HostOp,
};

impl<'a> Parser<'a> {
    pub(super) fn scoped_file_call(
        &mut self,
        op: HostOp,
        args: Vec<Actual>,
        site: SourceSpan,
        start: usize,
    ) -> Result<Operand, String> {
        match op {
            HostOp::StreamFile => {
                let [(count, _), (path, _)] = args.try_into().expect("checked streamFile arity");
                let count = self.scalar_value(count, &site)?.slot(site.line)?;
                let path = self.scalar_value(path, &site)?;
                self.scalar(path, ScalarOp::Stream(StreamOp::File { count }), site)
            }
            HostOp::WithFile => {
                let [(path, _), (mode, mode_site), (callback, callback_site)] =
                    args.try_into().expect("checked withFile arity");
                if mode != Operand::ReadOnly {
                    return Err(format!(
                        "line {}: withFile expects ReadOnly mode",
                        mode_site.line
                    ));
                }
                let path = self.scalar_value(path, &site)?;
                let Operand::Function(index) = callback else {
                    return Err(format!(
                        "line {}: withFile expects a callback accepting one scoped file borrow",
                        callback_site.line
                    ));
                };
                let function = self.functions[index].clone();
                if self.callee_arity(function.callee) != function.actuals.len() + 1 {
                    return Err(format!(
                        "line {}: withFile expects a callback accepting one scoped file borrow",
                        callback_site.line
                    ));
                }
                let scope = self.scope_parents.len();
                let body = self.lazy_block(|p| {
                    let mut actuals = function.actuals;
                    actuals.push((Operand::FileLoan(scope), site.clone()));
                    let result = p.invoke_callee(
                        function.callee,
                        actuals,
                        callback_site.clone(),
                        start,
                        function.restriction,
                    )?;
                    p.scalar_value(result, &callback_site)
                })?;
                self.scalar(path, ScalarOp::WithFile { scope, body }, site)
            }
            HostOp::ReadUpTo => {
                let [(count, _), (file, file_site)] =
                    args.try_into().expect("checked readUpTo arity");
                let Operand::FileLoan(scope) = file else {
                    return Err(format!(
                        "line {}: readUpTo needs the scoped file borrow lent by withFile",
                        file_site.line
                    ));
                };
                let mut current = self.scope;
                while current != scope {
                    if current == 0 {
                        return Err(borrow_escape(file_site.line));
                    }
                    current = self.scope_parents[current];
                }
                let count = self.scalar_value(count, &site)?;
                self.scalar(count, ScalarOp::ReadUpTo { scope }, site)
            }
            _ => unreachable!("file intrinsic"),
        }
    }

    pub(super) fn borrows_file(&self, value: Operand) -> bool {
        match value {
            Operand::FileLoan(_) => true,
            Operand::Function(index) => self.functions[index].borrows_file,
            _ => false,
        }
    }

    pub(super) fn resource_safe_product(
        &mut self,
        product: Product<'a, Operand>,
        line: usize,
    ) -> Result<Operand, String> {
        let borrows_file = match &product {
            Product::Record(fields) => fields.iter().any(|(_, value)| self.borrows_file(*value)),
            Product::Tuple(values) => values.iter().any(|value| self.borrows_file(*value)),
        };
        if borrows_file {
            return Err(borrow_escape(line));
        }
        Ok(self.product(product))
    }
}

pub(super) fn borrow_escape(line: usize) -> String {
    format!("line {line}: scoped file borrow cannot escape withFile or be moved into a value")
}
