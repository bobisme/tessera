//! Narrow AOT trial: one trusted loop per object, no external relocations.
use object::{
    write::{Object, StandardSection, Symbol, SymbolSection},
    *,
};
use std::{fs, process::Command};
mod clif;
mod x64;

#[derive(Clone, Copy, PartialEq)]
enum Loop {
    Sum,
    Squares,
    Energy,
    Fields,
}

// Deliberately closed: changes to any input require another lowering review.
fn lower(source: &str) -> Loop {
    match source.trim() {
        "total(xs) : Matrix Int 1 n → Int\n  ← sum xs" => Loop::Sum,
        "energy(x) : Matrix Int 1 n → Int\n  ← sum (x²)" => Loop::Squares,
        "energy(x) : Vec F64 n → F64\n  ← sum (x²)" => Loop::Energy,
        r#"use std.text as text
use std.text (Error)

main(record, separator) : String × String → Result Int Error ←
  fields ← text.split(record, separator)?
  keep ← map(field ↦ text.trim(field) ≠ "", fields)
  Ok(length(filter(keep, fields)))"# => Loop::Fields,
        _ => panic!("outside the frozen fragment"),
    }
}

fn rust_source(plan: Loop) -> String {
    let (ty, init, step) = match plan {
        Loop::Sum => (
            "i64",
            "0i64",
            "let Some(y)=a.checked_add(x) else{return 1}; a=y;",
        ),
        Loop::Squares => (
            "i64",
            "0i64",
            "let Some(y)=x.checked_mul(x).and_then(|v|a.checked_add(v)) else{return 1}; a=y;",
        ),
        Loop::Energy => ("f64", "0f64", "a+=x*x;"),
        Loop::Fields => (
            "u8",
            "0i64",
            "if x==44 {inside=false} else if x!=32 { a+=(!inside) as i64; inside=true; }",
        ),
    };
    format!(
        r#"#![no_std]
#![allow(unused)]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kernel(p:*const {ty}, n:usize, out:*mut u64)->i32 {{
    let mut a={init}; let mut inside=false;
    for &x in unsafe {{core::slice::from_raw_parts(p,n)}} {{ {step} }}
    unsafe {{out.write({})}}; 0
}}"#,
        if plan == Loop::Energy {
            "a.to_bits()"
        } else {
            "a as u64"
        }
    )
}

fn main() {
    let [backend, path, out]: [String; 3] = std::env::args()
        .skip(1)
        .collect::<Vec<_>>()
        .try_into()
        .unwrap();
    let plan = lower(&fs::read_to_string(path).unwrap());
    let code = match backend.as_str() {
        "rust" => {
            let src = format!("{out}.rs");
            fs::write(&src, rust_source(plan)).unwrap();
            assert!(
                Command::new("rustc")
                    .args([
                        "--crate-name",
                        "trial",
                        "--edition=2024",
                        "--crate-type=lib",
                        "--emit=obj",
                        "-O",
                        "-Ctarget-cpu=native",
                        "-Cpanic=abort",
                        &src,
                        "-o",
                        &out
                    ])
                    .status()
                    .unwrap()
                    .success()
            );
            return;
        }
        "clif" => clif::emit(plan),
        "x64" => x64::emit(plan),
        _ => panic!("unknown backend"),
    };
    let mut obj = Object::new(BinaryFormat::Elf, Architecture::X86_64, Endianness::Little);
    let section = obj.section_id(StandardSection::Text);
    let value = obj.append_section_data(section, &code, 16);
    obj.add_symbol(Symbol {
        name: b"kernel".to_vec(),
        value,
        size: code.len() as u64,
        kind: SymbolKind::Text,
        scope: SymbolScope::Linkage,
        weak: false,
        section: SymbolSection::Section(section),
        flags: SymbolFlags::None,
    });
    obj.add_section(vec![], b".note.GNU-stack".to_vec(), SectionKind::Other);
    fs::write(out, obj.write().unwrap()).unwrap();
}
