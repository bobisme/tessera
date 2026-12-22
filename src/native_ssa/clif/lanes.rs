//! Lanes of rows without a call. `LaneAccess` lists the helpers that this
//! replaces, and `runtime/native_cpu/rows_v1.rs` describes the storage.
use super::{
    super::rows::{LaneAccess, NESTED_HEADER, ROOT_HEADER},
    *,
};

impl Lowering<'_, '_> {
    /// Continue in a new block if a buffer is not empty. Return the block for
    /// what follows either way.
    pub(super) fn unless_empty(&mut self, buffer: ValueId) -> Block {
        let (_, count) = self.value(buffer).buffer();
        let work = self.builder.create_block();
        let after = self.builder.create_block();
        self.builder.ins().brif(count, work, &[], after, &[]);
        self.builder.switch_to_block(work);
        after
    }

    /// Text already has the storage of its bytes. The empty handle is zero.
    pub(super) fn encode(&mut self, text: ValueId, bytes: ValueId) {
        let (address, count) = self.value(text).buffer();
        let none = self.builder.ins().iconst(I64, 0);
        let address = self.builder.ins().select(count, address, none);
        self.values[bytes.1] = Some(Repr::Buffer(address, count));
    }

    /// The results are those of the helper: zero and false outside the rows.
    pub(super) fn lane(&mut self, access: LaneAccess, args: &[ValueId], results: &[ValueId]) {
        let (block, count) = self.value(args[0]).buffer();
        let row = self.value(args[1]).scalar();
        let [width, at] = [args.len() - 2, args.len() - 1].map(|n| self.value(args[n]).scalar());
        let inside = self.builder.create_block();
        let done = self.builder.create_block();
        let types = match (access, results) {
            (LaneAccess::Store, _) => vec![],
            (LaneAccess::Word, &[value, _]) => {
                let Type::Scalar(ty) = self.body.value_types[value.1] else {
                    unreachable!("verified word lane")
                };
                vec![scalar_type(ty)]
            }
            _ => vec![I64, I64],
        };
        let mut outside = Vec::new();
        for &ty in &types {
            self.builder.append_block_param(done, ty);
            outside.push(zero(&mut self.builder, ty).into());
        }
        let held = self.builder.ins().icmp(IntCC::UnsignedLessThan, row, count);
        self.builder.ins().brif(held, inside, &[], done, &outside);
        self.builder.switch_to_block(inside);

        let flags = MemFlags::new();
        let start = self.builder.ins().imul(row, width);
        let word = self.builder.ins().iadd(start, at);
        let offset = self.builder.ins().ishl_imm(word, 3);
        let mut found: Vec<BlockArg> = Vec::new();
        if access == LaneAccess::Store {
            let value = self.value(args[3]).scalar();
            let cell = self.builder.ins().iadd(block, offset);
            self.builder
                .ins()
                .store(flags, value, cell, ROOT_HEADER as i32);
        } else {
            let schema = self.builder.ins().load(I64, flags, block, 0);
            let nested = self
                .builder
                .ins()
                .icmp_imm(IntCC::SignedLessThan, schema, 0);
            let [inner, outer] =
                [NESTED_HEADER, ROOT_HEADER].map(|bytes| self.builder.ins().iconst(I64, bytes));
            let header = self.builder.ins().select(nested, inner, outer);
            let cells = self.builder.ins().iadd(block, header);
            let cell = self.builder.ins().iadd(cells, offset);
            if access == LaneAccess::Word {
                found.push(self.builder.ins().load(types[0], flags, cell, 0).into());
            } else {
                // A nested block holds its distance from the arena.
                let place = self.builder.ins().load(I64, flags, block, 8);
                let back = self.builder.ins().isub(block, place);
                let arena = self.builder.ins().select(nested, back, place);
                let first = self.builder.ins().load(I64, flags, cell, 0);
                let length = self.builder.ins().load(I64, flags, cell, 8);
                let mut address = self.builder.ins().iadd(arena, first);
                if access == LaneAccess::Collection {
                    // The top bit marks the address of a separate allocation.
                    let own = self.builder.ins().band_imm(first, i64::MAX);
                    let apart = self.builder.ins().icmp_imm(IntCC::SignedLessThan, first, 0);
                    address = self.builder.ins().select(apart, own, address);
                }
                let none = self.builder.ins().iconst(I64, 0);
                let address = self.builder.ins().select(length, address, none);
                found.extend([BlockArg::from(address), BlockArg::from(length)]);
            }
        }
        self.builder.ins().jump(done, &found);
        self.builder.switch_to_block(done);
        let (&flag, values) = results.split_last().expect("a lane flag");
        self.values[flag.1] = Some(Repr::Scalar(held));
        if let &[value] = values {
            self.values[value.1] = Some(match *self.builder.block_params(done) {
                [word] => Repr::Scalar(word),
                [address, length] => Repr::Buffer(address, length),
                _ => unreachable!("one lane"),
            });
        }
    }
}
