//! Approved synchronous collector calls for primitive scalar snapshot builds.
use super::{Effect, FunctionId, Module, Signature, Type, Verified};

const COLLECTORS: [(Type, &str); 4] = [
    (Type::I64, "nc_snapshot_i64_v1"),
    (Type::BOOL, "nc_snapshot_bool_v1"),
    (Type::F32, "nc_snapshot_f32_v1"),
    (Type::F64, "nc_snapshot_f64_v1"),
];

pub(crate) struct Collectors([Option<FunctionId>; 4]);

fn specs() -> &'static [(Type, &'static str, Signature); 4] {
    static SPECS: std::sync::LazyLock<[(Type, &str, Signature); 4]> =
        std::sync::LazyLock::new(|| {
            COLLECTORS.map(|(ty, name)| {
                (
                    ty,
                    name,
                    Signature {
                        params: vec![Type::I64, ty],
                        effects: [Effect::Host].into(),
                        ..Signature::default()
                    },
                )
            })
        });
    &SPECS
}

impl Collectors {
    pub(crate) fn declare(
        module: &mut Module,
        types: impl IntoIterator<Item = Type>,
    ) -> Result<Self, super::Error> {
        let mut required = [false; 4];
        for ty in types {
            required[collector_index(ty)] = true;
        }
        let mut ids = [None; 4];
        for (i, (_, name, signature)) in specs().iter().enumerate() {
            if required[i] {
                ids[i] = Some(module.declare(*name, signature.clone())?);
            }
        }
        Ok(Self(ids))
    }

    pub(crate) fn get(&self, ty: Type) -> FunctionId {
        self.0[collector_index(ty)].expect("collector declared for typed slot")
    }
}

fn collector_index(ty: Type) -> usize {
    COLLECTORS
        .iter()
        .position(|&(kind, _)| kind == ty)
        .expect("primitive snapshot slot")
}

pub(crate) fn admitted(module: Verified<'_>) -> Vec<(&'static str, &'static Signature)> {
    specs()
        .iter()
        .filter_map(|(_, name, signature)| {
            module
                .functions
                .iter()
                .any(|function| {
                    function.body.is_none()
                        && function.name == *name
                        && function.signature == *signature
                })
                .then_some((*name, signature))
        })
        .collect()
}
