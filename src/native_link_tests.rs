//! One real LLVM-emitted SSA object through the public linker boundary.
use super::{CpuPolicy, LinkRequest, TARGET, link, runtime_package};
use crate::native_ssa::{Constant, Metadata, Module, Op, Signature, Terminator, Type, llvm};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
    process::Command,
};

#[test]
fn links_an_actual_llvm_ssa_object() {
    let Some(helper) = llvm::toolchain::Helper::for_tests() else {
        return;
    };
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let mut module = Module::default();
    let f = module
        .declare(
            "add_one",
            Signature {
                params: vec![Type::I64],
                results: vec![Type::I64],
                ..Signature::default()
            },
        )
        .unwrap();
    module
        .define(f, Metadata::default(), |b| {
            let entry = b.entry();
            let input = b.params(entry)?[0];
            let one = b.emit(entry, Op::Const(Constant::I64(1)), Metadata::default())?[0];
            let result = b.emit(entry, Op::WrapAdd(input, one), Metadata::default())?[0];
            b.terminate(entry, Terminator::Return(vec![result]), Metadata::default())
        })
        .unwrap();
    let ir = llvm::emit(module.verify().unwrap(), &[]).unwrap();
    fs::write(root.join("module.ll"), ir).unwrap();
    helper
        .compile_object(
            &root.join("module.ll"),
            &root.join("module.o"),
            llvm::toolchain::Optimization::O3,
        )
        .unwrap();
    fs::write(
        root.join("launcher.c"),
        r#"
#include <stdint.h>
extern uint32_t tessera_fn_0(const uint64_t *,uint64_t *,uint64_t *);
int main(void) { uint64_t in=41,out=0,fail[3]={0}; return tessera_fn_0(&in,&out,fail) || out!=42; }
"#,
    )
    .unwrap();
    let output = Command::new("cc")
        .arg("-c")
        .arg(root.join("launcher.c"))
        .arg("-o")
        .arg(root.join("launcher.o"))
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let runtime = root.join("runtime");
    fs::create_dir(&runtime).unwrap();
    let output = Command::new("cc")
        .args(["-c", "-fPIC", "-ffreestanding"])
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("runtime/native_cpu/package_core_v1.c"))
        .arg("-o")
        .arg(runtime.join("core.o"))
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let identity = runtime_package::Identity {
        target: TARGET.into(),
        abi: "tessera-native-cpu-v1.0".into(),
        toolchain: "test".into(),
        features: BTreeSet::from(["base".into(), "array".into()]),
    };
    let requirement = runtime_package::Requirement {
        identity,
        components: BTreeSet::from(["core".into()]),
        available_system_requirements: BTreeSet::new(),
        tools: BTreeMap::new(),
    };
    let spec = runtime_package::Spec {
        identity: runtime_package::Identity {
            target: TARGET.into(),
            abi: "tessera-native-cpu-v1.0".into(),
            toolchain: "test".into(),
            features: BTreeSet::from(["base".into(), "array".into()]),
        },
        components: BTreeMap::from([("core".into(), "core.o".into())]),
        component_requirements: BTreeMap::new(),
        component_dependencies: BTreeMap::new(),
        tools: BTreeMap::new(),
    };
    runtime_package::create(&runtime, spec).unwrap();
    link(&LinkRequest {
        target: TARGET,
        cpu_policy: CpuPolicy::X86_64Baseline,
        emitter_object: &root.join("module.o"),
        launcher_objects: &[root.join("launcher.o")],
        runtime_directory: &runtime,
        runtime_requirement: &requirement,
        destination: &root.join("app"),
        cc: Path::new("cc"),
        linker: super::LinkerChoice::Auto,
        symbols: false,
    })
    .unwrap();
    assert!(Command::new(root.join("app")).status().unwrap().success());
}
