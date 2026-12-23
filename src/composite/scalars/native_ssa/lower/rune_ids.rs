//! Emit `runeIds` as a search of the alphabet for each rune of the text.
use super::{Builder, Lowering, one, sequences::in_bounds};
use crate::composite::scalars::{
    native_ssa::{
        aggregate::{Case, Emit},
        rune_ids::RuneIds,
        sequence::BUFFER,
    },
    patterns::SumCase,
};
use crate::native_ssa::{
    BlockId, Compare, Constant, Edge, Error, Metadata, Op, Terminator, Type, ValueId,
};

impl Lowering<'_> {
    /// Replace each rune of the text by its place in the alphabet. The first
    /// place of a repeated rune counts, and the first rune that has none ends
    /// the loop with its place in the text.
    ///
    /// The time grows with the length of the alphabet (bn-1f3hr). The parsers
    /// of `std` have at most 36 runes in it.
    pub(super) fn rune_ids(
        &mut self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        index: usize,
        spec: RuneIds,
        metadata: &Metadata,
    ) -> Result<Vec<ValueId>, Error> {
        let text = self.plan.steps[index].src;
        let mut words = |slot| {
            let runes = Op::Call(spec.runes, vec![self.value(slot)]);
            let runes = self.build(builder, block, runes, Type::ROWS, spec.refused, metadata)?;
            let words = Op::Call(spec.words, runes);
            let words = self.build(builder, block, words, BUFFER, spec.refused, metadata)?;
            Ok(words[0])
        };
        let ids = words(text)?;
        let alphabet = words(spec.alphabet)?;
        let zero = one(builder, *block, Op::Const(Constant::I64(0)), metadata)?;
        let unit = one(builder, *block, Op::Const(Constant::I64(1)), metadata)?;

        let runes = builder.block(&[Type::I64], metadata.clone())?;
        let mut replace = builder.block(&[], metadata.clone())?;
        let letters = builder.block(&[Type::I64], metadata.clone())?;
        let mut compare = builder.block(&[], metadata.clone())?;
        let next = builder.block(&[], metadata.clone())?;
        let mut found = builder.block(&[], metadata.clone())?;
        // Whether a rune was missing, and where.
        let done = builder.block(&[Type::BOOL, Type::I64], metadata.clone())?;
        let end = |builder: &mut Builder<'_>, block, exit| {
            builder.terminate(block, exit, metadata.clone())
        };

        end(builder, *block, Terminator::Jump(Edge::new(runes, [zero])))?;
        let at = builder.params(runes)?[0];
        let len = one(builder, runes, Op::Len(ids), metadata)?;
        let more = one(builder, runes, Op::Compare(Compare::Lt, at, len), metadata)?;
        let no = one(builder, runes, Op::Const(Constant::Bool(false)), metadata)?;
        let all = Edge::new(done, [no, zero]);
        end(
            builder,
            runes,
            Terminator::Branch(more, Edge::new(replace, []), all),
        )?;

        in_bounds(builder, &mut replace, ids, at, spec.invalid, metadata)?;
        let rune = one(builder, replace, Op::Load(ids, at), metadata)?;
        end(
            builder,
            replace,
            Terminator::Jump(Edge::new(letters, [zero])),
        )?;

        let id = builder.params(letters)?[0];
        let len = one(builder, letters, Op::Len(alphabet), metadata)?;
        let more = one(
            builder,
            letters,
            Op::Compare(Compare::Lt, id, len),
            metadata,
        )?;
        let yes = one(builder, letters, Op::Const(Constant::Bool(true)), metadata)?;
        let missing = Edge::new(done, [yes, at]);
        end(
            builder,
            letters,
            Terminator::Branch(more, Edge::new(compare, []), missing),
        )?;

        in_bounds(builder, &mut compare, alphabet, id, spec.invalid, metadata)?;
        let letter = one(builder, compare, Op::Load(alphabet, id), metadata)?;
        let same = Op::Compare(Compare::Eq, rune, letter);
        let same = one(builder, compare, same, metadata)?;
        end(
            builder,
            compare,
            Terminator::Branch(same, Edge::new(found, []), Edge::new(next, [])),
        )?;
        // Both places are below a length, so adding one can not wrap.
        let after = one(builder, next, Op::WrapAdd(id, unit), metadata)?;
        end(builder, next, Terminator::Jump(Edge::new(letters, [after])))?;

        in_bounds(builder, &mut found, ids, at, spec.invalid, metadata)?;
        one(builder, found, Op::Store(ids, at, id), metadata)?;
        let after = one(builder, found, Op::WrapAdd(at, unit), metadata)?;
        end(builder, found, Terminator::Jump(Edge::new(runes, [after])))?;

        *block = done;
        let params = builder.params(done)?;
        let (failed, at) = (params[0], params[1]);
        let shape = &self.steps[index].shape;
        let [ok, error] = [SumCase::Ok, SumCase::Err].map(Case::Sum);
        let [ok, error] = [ok, error].map(|case| shape.alternative(&case));
        let mut emit = Emit {
            builder,
            block: *block,
            metadata,
        };
        let [good, bad] = [ok.0, error.0].map(|tag| Op::Const(Constant::I64(tag as i64)));
        let (good, bad) = (emit.one(good)?, emit.one(bad)?);
        let tag = emit.one(Op::Select(failed, bad, good))?;
        // An Err holds no ids, and joins would copy those of a failed text.
        let none = emit.one(Op::EmptySpan)?;
        let ids = emit.one(Op::Select(failed, none, ids))?;
        let mut values = vec![tag; shape.width()];
        values[ok.2.start] = ids;
        values[error.2.start] = at;
        Ok(values)
    }
}
