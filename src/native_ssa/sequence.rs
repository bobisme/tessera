//! Exact private runtime declarations for the Seq Int word ABI.
use super::{
    Effect, FunctionId, Module, Scalar, Signature, Type, Verified,
    storage::{Contract, Contracts, Owner, Param, ResultMode},
};

const NAME: &str = "nc_seq_i64_get_v1";
pub(crate) const BUFFER: Type = Type::Buffer(Scalar::I64);
pub(crate) const OWNED: ResultMode = ResultMode::Allocate {
    owner: Owner::Unique,
    length: None,
};

#[derive(Clone, Copy)]
pub(crate) enum Helper {
    Get,
    Allocate,
    Copy,
    Release,
    TableBuild,
    TableChange,
    TableQuery,
    TableEqual,
    TableFrequencies,
    TablePair,
    TableSorted,
}

impl Helper {
    const ALL: [Self; 11] = [
        Self::Get,
        Self::Allocate,
        Self::Copy,
        Self::Release,
        Self::TableBuild,
        Self::TableChange,
        Self::TableQuery,
        Self::TableEqual,
        Self::TableFrequencies,
        Self::TablePair,
        Self::TableSorted,
    ];

    fn spec(self) -> (&'static str, Signature, Contract) {
        const LOAN: (Type, Param) = (BUFFER, Param::Read);
        const INT: (Type, Param) = (Type::I64, Param::Scalar);
        const NUMBER: (Type, ResultMode) = (Type::I64, ResultMode::Scalar);
        const FLAG: (Type, ResultMode) = (Type::BOOL, ResultMode::Scalar);
        const OWNER: (Type, ResultMode) = (BUFFER, OWNED);
        let (name, params, results, effects): (_, &[_], &[_], &[_]) = match self {
            Self::Get => (NAME, &[LOAN, INT], &[NUMBER, FLAG], &[Effect::ReadMemory]),
            Self::Allocate => (
                "nc_seq_i64_alloc_v1",
                &[INT],
                &[OWNER, FLAG],
                &[Effect::Host],
            ),
            Self::Copy => (
                "nc_seq_i64_copy_v1",
                &[LOAN],
                &[OWNER, FLAG],
                &[Effect::ReadMemory, Effect::Host],
            ),
            Self::Release => (
                "nc_seq_i64_release_v1",
                &[(BUFFER, Param::Release(Owner::Unique))],
                &[],
                &[Effect::Host],
            ),
            Self::TableBuild => (
                "nc_table_i64_build_v1",
                &[LOAN, INT],
                &[OWNER, FLAG],
                &[Effect::ReadMemory, Effect::Host],
            ),
            Self::TableChange => (
                "nc_table_i64_change_v1",
                &[LOAN, INT, INT, INT, INT],
                &[OWNER, FLAG],
                &[Effect::ReadMemory, Effect::Host],
            ),
            Self::TableQuery => (
                "nc_table_i64_query_v1",
                &[LOAN, INT, INT],
                &[NUMBER, FLAG],
                &[Effect::ReadMemory, Effect::Host],
            ),
            Self::TableEqual => (
                "nc_table_i64_equal_v1",
                &[LOAN, INT, LOAN],
                &[FLAG],
                &[Effect::ReadMemory, Effect::Host],
            ),
            Self::TableFrequencies => (
                "nc_table_i64_frequencies_v1",
                &[LOAN],
                &[OWNER, NUMBER],
                &[Effect::ReadMemory, Effect::Host],
            ),
            Self::TablePair => (
                "nc_table_i64_pair_v1",
                &[LOAN, INT],
                &[NUMBER, NUMBER, FLAG],
                &[Effect::ReadMemory],
            ),
            Self::TableSorted => (
                "nc_table_i64_sorted_v1",
                &[LOAN, INT],
                &[(Type::TEXT, super::text::OWNED_TEXT), FLAG],
                &[Effect::ReadMemory, Effect::Host],
            ),
        };
        let signature = Signature {
            params: params.iter().map(|p| p.0).collect(),
            results: results.iter().map(|r| r.0).collect(),
            effects: effects.iter().copied().collect(),
            can_fail: false,
        };
        let contract = Contract {
            params: params.iter().map(|p| p.1).collect(),
            results: results.iter().map(|r| r.1).collect(),
        };
        (name, signature, contract)
    }

    pub(crate) fn declare(
        self,
        module: &mut Module,
        contracts: &mut Contracts,
    ) -> Result<FunctionId, String> {
        let (name, signature, contract) = self.spec();
        if let Some(index) = module.functions.iter().position(|f| f.name == name) {
            let id = FunctionId(index);
            if module.functions[index].body.is_none()
                && module.functions[index].signature == signature
                && contracts.get(&id) == Some(&contract)
            {
                return Ok(id);
            }
            return Err("incompatible sequence runtime declaration".into());
        }
        let id = module.declare(name, signature).map_err(|e| e.to_string())?;
        contracts.insert(id, contract);
        Ok(id)
    }
}

pub(crate) fn admitted(module: Verified<'_>) -> Vec<(&'static str, &'static Signature)> {
    static SPECS: std::sync::LazyLock<[(&str, Signature, Contract); Helper::ALL.len()]> =
        std::sync::LazyLock::new(|| Helper::ALL.map(Helper::spec));
    SPECS
        .iter()
        .filter_map(|(name, signature, _)| {
            module
                .functions
                .iter()
                .any(|f| f.body.is_none() && f.name == *name && f.signature == *signature)
                .then_some((*name, signature))
        })
        .collect()
}

#[cfg(all(
    test,
    feature = "native-cranelift",
    target_os = "linux",
    target_arch = "x86_64",
    target_env = "gnu"
))]
mod tests {
    use super::*;
    use crate::native_ssa::{
        Op, Terminator, clif, llvm,
        tests::{end, plain},
    };
    use std::{fs, path::Path, process::Command};

    #[test]
    fn runtime_declaration_refuses_untrusted_symbol_collisions() {
        let mut module = Module::default();
        let id = module.declare(NAME, Signature::default()).unwrap();
        let mut contracts = Contracts::new();
        assert!(Helper::Get.declare(&mut module, &mut contracts).is_err());
        assert!(!contracts.contains_key(&id));
        assert!(admitted(module.verify().unwrap()).is_empty());
    }

    #[test]
    fn read_only_get_is_storage_verified_and_executes_on_both_emitters() {
        // Exercise the production std.seq definition independently of the
        // hand-built SSA caller.
        let reference_dir = tempfile::tempdir().unwrap();
        let source = reference_dir.path().join("entry.tes");
        fs::write(&source, "use std.seq (get)\nmain(items, i) : Seq Int × Int → Int ←\n  match get(i, items)\n    Some(value) → value\n    None() → -99\n").unwrap();
        let linked = crate::modules::Project::load(&source)
            .unwrap()
            .link()
            .unwrap();
        let plan = linked.scalar_plan().unwrap();
        for (input, result) in [
            ("[[],0]", -99),
            ("[[-5,0,9223372036854775807],-1]", -99),
            ("[[-5,0,9223372036854775807],0]", -5),
            ("[[-5,0,9223372036854775807],1]", 0),
            ("[[-5,0,9223372036854775807],2]", i64::MAX),
            ("[[-5,0,9223372036854775807],3]", -99),
            ("[[-5,0,9223372036854775807],9223372036854775807]", -99),
        ] {
            let actual = plan
                .scalar_plan()
                .run_ordered(input, false, None, true, false)
                .unwrap();
            assert_eq!(actual, (format!("⟨result: {result}⟩"), vec![]), "{input}");
        }
        let mut module = Module::default();
        let mut contracts = Contracts::new();
        let helper = Helper::Get.declare(&mut module, &mut contracts).unwrap();
        assert_eq!(
            Helper::Get.declare(&mut module, &mut contracts).unwrap(),
            helper
        );
        let (_, signature, contract) = Helper::Get.spec();
        let entry = module.declare("get_entry", signature).unwrap();
        contracts.insert(entry, contract);
        module
            .define(entry, plain(), |b| {
                let block = b.entry();
                let args = b.params(block)?.to_vec();
                let result = b.emit(block, Op::Call(helper, args), plain())?;
                end(b, block, Terminator::Return(result))
            })
            .unwrap();
        let verified = module.verify().unwrap();
        verified.verify_storage(&contracts).unwrap();
        let admitted = admitted(verified);
        assert_eq!(admitted.len(), 1);
        assert!(clif::emit(verified, &[]).is_err());
        assert!(llvm::emit(verified, &[]).is_err());
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let runtime =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("runtime/native_cpu/sequence_i64_v1.rs");
        let fixture = format!(
            r#"
#[path = {runtime:?}] mod runtime;
unsafe extern "C" {{ fn tessera_fn_{}(args: *const u64, out: *mut u64, fail: *mut u64) -> u32; }}
fn main() {{
    let values = [-5_i64, 0, i64::MAX];
    for (len, index, value, present) in [(0,0,0,0), (3,-1,0,0), (3,0,-5,1), (3,1,0,1), (3,2,i64::MAX,1), (3,3,0,0), (3,i64::MAX,0,0)] {{
        let args = [values.as_ptr() as u64, len, index as u64];
        let mut out = [42_u64; 3]; let mut fail = [91_u64; 3];
        assert_eq!(unsafe {{ tessera_fn_{}(args.as_ptr(), out.as_mut_ptr(), fail.as_mut_ptr()) }}, 0);
        assert_eq!(out, [value as u64,present,42]);
        assert_eq!(fail, [91,91,91]);
    }}
}}
"#,
            entry.0, entry.0
        );
        fs::write(root.join("fixture.rs"), fixture).unwrap();
        let clif_object = root.join("clif.o");
        fs::write(&clif_object, clif::emit(verified, &admitted).unwrap()).unwrap();
        run_object(root, &clif_object);
        let ir = root.join("llvm.ll");
        let llvm_object = root.join("llvm.o");
        fs::write(&ir, llvm::emit(verified, &admitted).unwrap()).unwrap();
        let clang = llvm::toolchain::Clang::discover().expect("clang-23 required");
        for level in [
            llvm::toolchain::Optimization::O0,
            llvm::toolchain::Optimization::O3,
        ] {
            clang.compile_object(&ir, &llvm_object, level).unwrap();
            run_object(root, &llvm_object);
        }
    }

    fn run_object(root: &Path, object: &Path) {
        let output = Command::new("rustc")
            .current_dir(root)
            .args(["--edition=2024", "fixture.rs", "-o", "fixture"])
            .arg("-C")
            .arg(format!("link-arg={}", object.display()))
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let output = Command::new(root.join("fixture")).output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}
