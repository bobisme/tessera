//! Fuse a literal split consumed only by a trimmed nonempty field count.
use super::super::{Binary as Comparison, Plan, Scalar, ScalarOp, Sum as Variant, TextOp};
use super::DataPlan;
use icu_properties::{CodePointSetData, props::WhiteSpace};

impl DataPlan {
    pub(super) fn plan_fields(&mut self, plan: &Plan, length: usize, uses: &[usize]) {
        use ScalarOp::*;
        // Match the checked graph, including the lazy Result wrapper of
        // std.text.split. Leave the separator test and error arm untouched.
        let Some(start) = length.checked_sub(13) else {
            return;
        };
        let [
            split,
            ok,
            select,
            typed,
            fields,
            item,
            input,
            trim,
            output,
            empty,
            neq,
            map,
            filter,
            len,
        ] = &plan.steps[start..=length]
        else {
            return;
        };
        let Text(TextOp::SplitLiteral, [Some(separator), None]) = split.op else {
            return;
        };
        let Select {
            arms: [err, success],
            lazy: true,
        } = &select.op
        else {
            return;
        };
        let Map {
            item: arg,
            body,
            parallel: false,
        } = &map.op
        else {
            return;
        };
        // Step k produces slot k+1. No other consumer may see an elided
        // sequence, including a return value or a captured field list.
        let base = start + 1;
        if start == 0
            || !matches!(ok.op, Sum(Variant::Ok))
            || ok.src != base
            || success.steps != (start..start + 2)
            || success.result != base + 1
            || err.result != start
            || !matches!(plan.steps[start - 1].op, Sum(Variant::Err))
            || !matches!(typed.op, Ascribe(_, None))
            || typed.src != base + 2
            || !matches!(fields.op, Sum(Variant::Propagate))
            || fields.src != base + 3
            || uses[base..base + 5] != [1, 1, 1, 1, 3]
            || !matches!(item.op, MapItem)
            || item.src != base + 4
            || *arg != base + 5
            || !matches!(input.op, Ascribe(_, None))
            || input.src != *arg
            || !matches!(trim.op, Text(TextOp::Trim, _))
            || trim.src != base + 6
            || !matches!(output.op, Ascribe(_, None))
            || output.src != base + 7
            || !matches!(&empty.op,Constant(Scalar::String(s),_) if s.is_empty())
            || !matches!(neq.op,Binary(Comparison::Unequal,rhs) if rhs==base+9)
            || neq.src != base + 8
            || body.steps != (start + 5..start + 11)
            || body.result != base + 10
            || map.src != base + 4
            || uses[base + 11] != 1
            || !matches!(filter.op,Text(TextOp::Filter,[Some(mask),None]) if mask==base+11)
            || filter.src != base + 4
            || uses[base + 12] != 1
            || len.src != base + 12
        {
            return;
        }
        self.deferred_splits.insert(start);
        self.field_counts.insert(length, (split.src, separator));
    }
}

pub(in crate::composite::scalars) fn count(text: &str, separator: &str) -> Scalar {
    let whitespace = CodePointSetData::new::<WhiteSpace>();
    // Trimming leaves a nonempty string iff some scalar is not whitespace.
    // Count is bounded by the input byte length plus one.
    Scalar::Int(
        text.split(separator)
            .filter(|field| field.chars().any(|c| !whitespace.contains(c)))
            .count() as i64,
    )
}
