"""trial7.py: on top of trial6.py. The slow calls compute: a table of large Ints in the runtime, equal ones share one entry, and
printing knows them. Only for programs of arithmetic, comparisons and text. Nothing is freed."""
import os
os.chdir("/home/bob/src/tessera/.maw/workspaces/wide-code")
def edit(path, *pairs):
    s = open(path).read()
    for a, b in pairs:
        assert s.count(a) == 1, (path, a[:120], s.count(a))
        s = s.replace(a, b)
    open(path, "w").write(s)

open("runtime/native_cpu/sequence_i64_v1.rs", "a").write('''
/// Trial of Ints beyond 64 bits (bn-ox7c5). Never to land.
pub mod large {
    use std::{cmp::Ordering, collections::HashMap};
    /// The lowest 2^32 words stand for entries of a table.
    const BAND: i64 = i64::MIN;
    #[derive(Clone, PartialEq, Eq, Hash)]
    struct Big {
        negative: bool,
        limbs: Vec<u64>,
    }
    static mut TABLE: Vec<Big> = Vec::new();
    static mut FOUND: Option<HashMap<Big, u32>> = None;

    impl Big {
        fn of(word: i64) -> Self {
            if word >> 32 == i64::from(i32::MIN) {
                return unsafe { (&*(&raw const TABLE))[(word - BAND) as usize].clone() };
            }
            Self { negative: word < 0, limbs: if word == 0 { vec![] } else { vec![word.unsigned_abs()] } }
        }

        fn word(mut self) -> i64 {
            while self.limbs.last() == Some(&0) {
                self.limbs.pop();
            }
            match self.limbs[..] {
                [] => return 0,
                [one] if one < 1 << 63 => return if self.negative { -(one as i64) } else { one as i64 },
                _ => {}
            }
            let found = unsafe { (*(&raw mut FOUND)).get_or_insert_default() };
            let table = unsafe { &mut *(&raw mut TABLE) };
            let id = *found.entry(self).or_insert_with_key(|big| {
                table.push(big.clone());
                table.len() as u32 - 1
            });
            BAND + i64::from(id)
        }

        fn size(&self, other: &Self) -> Ordering {
            self.limbs.len().cmp(&other.limbs.len()).then_with(|| self.limbs.iter().rev().cmp(other.limbs.iter().rev()))
        }

        fn add(self, other: Self) -> Self {
            if self.negative == other.negative {
                let (mut a, b) = if self.limbs.len() < other.limbs.len() { (other, self) } else { (self, other) };
                let mut carry = 0;
                for at in 0..a.limbs.len() {
                    let sum = u128::from(a.limbs[at]) + u128::from(b.limbs.get(at).copied().unwrap_or(0)) + carry;
                    a.limbs[at] = sum as u64;
                    carry = sum >> 64;
                }
                if carry > 0 { a.limbs.push(carry as u64) }
                return a;
            }
            let (mut a, b) = if self.size(&other).is_lt() { (other, self) } else { (self, other) };
            let mut borrow = false;
            for at in 0..a.limbs.len() {
                let (less, first) = a.limbs[at].overflowing_sub(b.limbs.get(at).copied().unwrap_or(0));
                let (less, second) = less.overflowing_sub(u64::from(borrow));
                a.limbs[at] = less;
                borrow = first || second;
            }
            a
        }

        fn mul(self, other: Self) -> Self {
            let mut limbs = vec![0; self.limbs.len() + other.limbs.len()];
            for (i, &a) in self.limbs.iter().enumerate() {
                let mut carry = 0;
                for (j, &b) in other.limbs.iter().enumerate() {
                    let sum = u128::from(a) * u128::from(b) + u128::from(limbs[i + j]) + carry;
                    limbs[i + j] = sum as u64;
                    carry = sum >> 64;
                }
                limbs[i + other.limbs.len()] = carry as u64;
            }
            Self { negative: self.negative != other.negative, limbs }
        }

        /// By one limb, truncated.
        fn div(mut self, other: Self) -> Self {
            assert!(other.limbs.len() == 1, "the trial divides by one limb");
            let mut rest = 0u128;
            for limb in self.limbs.iter_mut().rev() {
                let now = rest << 64 | u128::from(*limb);
                *limb = (now / u128::from(other.limbs[0])) as u64;
                rest = now % u128::from(other.limbs[0]);
            }
            self.negative ^= other.negative;
            self
        }
    }

    pub fn show(word: i64) -> String {
        if word >> 32 != i64::from(i32::MIN) { return word.to_string() }
        let mut big = Big::of(word);
        let mut parts = vec![];
        while big.limbs.iter().any(|&limb| limb != 0) {
            let mut rest = 0u128;
            for limb in big.limbs.iter_mut().rev() {
                let now = rest << 64 | u128::from(*limb);
                *limb = (now / 1_000_000_000) as u64;
                rest = now % 1_000_000_000;
            }
            parts.push(rest);
        }
        let mut text = if big.negative { "-".to_string() } else { String::new() };
        text += &parts.pop().unwrap_or(0).to_string();
        parts.iter().rev().for_each(|part| text += &format!("{part:09}"));
        text
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn nc_large_v1(args: *const i64, out: *mut i64, _: *mut u64) -> u32 {
        let [a, b, what] = unsafe { args.cast::<[i64; 3]>().read() };
        let (a, b) = (Big::of(a), Big::of(b));
        let order = |a: &Big, b: &Big| match (a.negative, b.negative) {
            (true, false) => Ordering::Less,
            (false, true) => Ordering::Greater,
            (false, _) => a.size(b),
            _ => b.size(a),
        };
        let word = match what {
            0 => a.add(b).word(),
            1 => a.add(Big { negative: !b.negative, limbs: b.limbs }).word(),
            2 => a.mul(b).word(),
            3 => a.div(b).word(),
            12 => order(&a, &b).is_lt().into(),
            13 => order(&a, &b).is_le().into(),
            14 => order(&a, &b).is_gt().into(),
            _ => order(&a, &b).is_ge().into(),
        };
        unsafe { out.write(word) };
        0
    }
}
''')
edit("runtime/native_cpu/rows_v1.rs", ("nc_rows_format_i64_v1: word => word as i64;", "nc_rows_format_i64_v1: word => super::sequence_i64_v1::large::show(word as i64);"))
edit("runtime/native_cpu/build_launcher.rs", ("-u,nc_rows_format_i64_v1\"", "-u,nc_rows_format_i64_v1,-u,nc_large_v1\""))
edit("runtime/native_cpu/launcher_flat.rs", ("    match status {\n        0 => {\n            if let Some(host)", "    match status {\n        0 | 2 => {\n            if let Some(host)"))
edit("runtime/native_cpu/launcher_v1.rs", ("    match status {\n        0 => {\n            snapshot_result?;", "    match status {\n        0 | 2 => {\n            snapshot_result?;"))
edit("src/native_ssa/clif.rs",
    ('.declare_function("nc_seq_i64_release_v1", Linkage::Import, &signature)\n        .map_err(codegen)?;\n    let mut wide', '.declare_function(if has("real") { "nc_large_v1" } else { "nc_seq_i64_release_v1" }, Linkage::Import, &signature)\n        .map_err(codegen)?;\n    let mut wide'),
    ("lowering.go_on(&mut object, cross, band, raw, words, 9, I8)", "lowering.go_on(&mut object, cross, band, raw, words, 10 + order as i64, I8)"),
    ('''                } else if let Op::Compare(order, a, b) = instruction.op
''', '''                } else if let Op::Checked(Math::Div, a, b) = instruction.op
                    && apart
                    && body.value_types[a.1] == Type::I64
                    && lowering.trial.large.as_ref().is_some_and(|set| set.contains(&a.1) || set.contains(&b.1))
                {
                    lowering.own = None;
                    let words = [a, b].map(|id| lowering.value(id).scalar());
                    let (raw, _) = checked(&mut lowering.builder, Math::Div, words[0], words[1]);
                    let zero = lowering.builder.ins().icmp_imm(IntCC::Equal, words[1], 0);
                    let band = lowering.in_band(&words);
                    let known = lowering.builder.ins().icmp_imm(IntCC::NotEqual, words[1], 0);
                    let band = lowering.builder.ins().band(band, known);
                    let value = lowering.go_on(&mut object, cross, band, raw, words, 3, I64);
                    lowering.values[instruction.results[0].1] = Some(Repr::Scalar(value));
                    lowering.values[instruction.results[1].1] = Some(Repr::Scalar(zero));
                } else if let Op::Compare(order, a, b) = instruction.op
'''))
