//! The functions of an F64 that the runtime has for `std.math` (bn-ckec8). They
//! are calls, so neither backend can compute one with mathematics of its own.
use super::{
    storage::{Contract, Contracts, Param, ResultMode},
    *,
};

/// What `f64Call` names, the symbol, and the number of operands.
const FUNCTIONS: [(&str, &str, usize); 14] = [
    ("acos", "nc_f64_acos_v1", 1),
    ("asin", "nc_f64_asin_v1", 1),
    ("atan", "nc_f64_atan_v1", 1),
    ("atan2", "nc_f64_atan2_v1", 2),
    ("cos", "nc_f64_cos_v1", 1),
    ("exp", "nc_f64_exp_v1", 1),
    ("ln", "nc_f64_ln_v1", 1),
    ("log10", "nc_f64_log10_v1", 1),
    ("log2", "nc_f64_log2_v1", 1),
    ("power", "nc_f64_power_v1", 2),
    ("remainder", "nc_f64_remainder_v1", 2),
    ("sin", "nc_f64_sin_v1", 1),
    ("tan", "nc_f64_tan_v1", 1),
    ("tanh", "nc_f64_tanh_v1", 1),
];

/// The result, then the address and length of the text of a failure. There is
/// none if the length is 0. Nothing releases that text ([`Problem`] sites with
/// `Dynamic::Text` end the program), so the function counts as pure.
fn signature(operands: usize) -> Signature {
    Signature {
        params: vec![Type::F64; operands],
        results: vec![Type::F64, Type::I64, Type::I64],
        effects: Default::default(),
        can_fail: false,
    }
}

/// The function of this name and the number of its operands, if there is one.
pub(crate) fn declare(
    name: &str,
    module: &mut Module,
    contracts: &mut Contracts,
) -> Result<Option<(FunctionId, usize)>, Error> {
    let found = FUNCTIONS.iter().find(|(known, ..)| *known == name);
    let Some(&(_, symbol, operands)) = found else {
        return Ok(None);
    };
    if let Some(index) = module.functions.iter().position(|f| f.name == symbol) {
        return Ok(Some((FunctionId(index), operands)));
    }
    let id = module.declare(symbol, signature(operands))?;
    let contract = Contract {
        params: vec![Param::Scalar; operands],
        results: vec![ResultMode::Scalar; 3],
    };
    contracts.insert(id, contract);
    Ok(Some((id, operands)))
}

pub(crate) fn admitted<'a>(module: Verified<'a>) -> Vec<(&'a str, &'a Signature)> {
    let functions = module.module().functions.iter();
    let found = functions.filter(|f| {
        let mut known = FUNCTIONS.iter();
        f.body.is_none()
            && known.any(|&(_, symbol, operands)| {
                f.name == symbol && f.signature == signature(operands)
            })
    });
    found.map(|f| (f.name.as_str(), &f.signature)).collect()
}
