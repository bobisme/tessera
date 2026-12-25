use super::*;
use crate::testing::property::Generators;

impl<'a> Parser<'a> {
    pub(super) fn property_inputs(&mut self, generators: &Generators<'a>) -> Result<(), String> {
        let span = self.token_span(self.pos);
        self.names.insert(generators.vector, Operand::Slot(0));
        for name in [generators.length, generators.index] {
            let slot = self.test_node(Node::PropertyInt, span.clone())?;
            self.names.insert(name, slot);
        }
        Ok(())
    }

    /// The slots of the vector and the index, as [`Self::property_inputs`] orders them.
    pub(super) const PROPERTY_NUMBERS: [usize; 2] = [0, 2];

    pub(super) fn property_requirement(&mut self, steps: &mut Vec<Step>) -> Result<(), String> {
        let (_, line) = self.current();
        self.pos += 1;
        let mut left = self.pipeline()?.slot(line)?;
        let mut compared = false;
        while let Some(op) = Comparison::parse(self.current().0) {
            self.pos += 1;
            let right = self.pipeline()?.slot(line)?;
            self.test_comparable(left, right, op)?;
            steps.push(Step {
                end: self.graph.nodes.len(),
                line,
                check: Check::Compare {
                    actual: left,
                    expected: right,
                    op,
                },
                requirement: true,
                coverage_marks: self.take_test_coverage_marks(),
            });
            compared = true;
            left = right;
        }
        if !compared {
            if self.graph.ty(left) != Ty::Bool {
                return Err(format!("line {line}: requires needs a Bool or comparison"));
            }
            steps.push(Step {
                end: self.graph.nodes.len(),
                line,
                check: Check::Assert(left),
                requirement: true,
                coverage_marks: self.take_test_coverage_marks(),
            });
        }
        if !self.current().0.is_empty() && self.current().1 == line {
            return Err(format!("line {line}: unexpected token in requires"));
        }
        Ok(())
    }
}
