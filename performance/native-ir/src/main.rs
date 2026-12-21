mod clif;
mod llvm;
use object::{
    write::{Object, StandardSection, Symbol, SymbolSection},
    *,
};
use std::{collections::BTreeMap, env, fs, path::Path, process::Command};
use tessera::composite::trial::Ir;

fn object(ir: &Ir, code: Option<&[u8]>) -> Vec<u8> {
    let mut obj = Object::new(BinaryFormat::Elf, Architecture::X86_64, Endianness::Little);
    let mut meta = vec![
        ir.inputs as u64,
        ir.real as u64,
        ir.text as u64,
        ir.shape.len() as u64,
        *ir.shape.first().unwrap_or(&1) as u64,
        *ir.shape.get(1).unwrap_or(&1) as u64,
    ];
    for &(line, op) in &ir.sites {
        meta.push(line as u64);
        meta.push(match op {
            "sum" => 1,
            "elementwise" => 2,
            "matmul" => 3,
            _ => 0,
        });
    }
    let bytes = meta
        .into_iter()
        .flat_map(u64::to_le_bytes)
        .collect::<Vec<_>>();
    let mut add = |name: &str, data: &[u8], s, kind| {
        let section = obj.section_id(s);
        let value = obj.append_section_data(section, data, 16);
        obj.add_symbol(Symbol {
            name: name.as_bytes().to_vec(),
            value,
            size: data.len() as u64,
            kind,
            scope: SymbolScope::Linkage,
            weak: false,
            section: SymbolSection::Section(section),
            flags: SymbolFlags::None,
        });
    };
    add(
        "meta",
        &bytes,
        StandardSection::ReadOnlyData,
        SymbolKind::Data,
    );
    if let Some(code) = code {
        add("kernel", code, StandardSection::Text, SymbolKind::Text)
    }
    obj.add_section(vec![], b".note.GNU-stack".to_vec(), SectionKind::Other);
    obj.write().unwrap()
}
fn run(mut args: impl Iterator<Item = String>) -> Result<(), Box<dyn std::error::Error>> {
    let start = std::time::Instant::now();
    let usage = "native-ir clif|llvm|both|ir SOURCE DEST [n=64,k=8,...]";
    let backend = args.next().ok_or(usage)?;
    let path = args.next().ok_or(usage)?;
    let out = args.next().ok_or(usage)?;
    let mut dims = BTreeMap::new();
    if let Some(s) = args.next() {
        for kv in s.split(',') {
            let (k, v) = kv.split_once('=').ok_or(usage)?;
            if dims.insert(k.to_string(), v.parse()?).is_some() {
                return Err("duplicate extent".into());
            }
        }
    }
    if args.next().is_some() {
        return Err(usage.into());
    }
    use tessera::modules::{
        Linked, Project, Workspace, has_interface, has_main, production_source,
    };
    let file = Path::new(&path);
    let raw = fs::read_to_string(file)?;
    let source = production_source(&raw);
    let linked = if !has_main(&source) && !has_interface(&source) && !Workspace::owns_file(file)? {
        Linked::standalone(file, source.into_owned())
    } else {
        Project::load(file)?.link()?
    };
    let mut ir = Ir::parse(&linked.source, &dims)?;
    for (line, _) in &mut ir.sites {
        if let Some((_, original)) = linked.origin(*line) {
            *line = original
        }
    }
    let timed = env::var_os("TRIAL_TIMES").is_some();
    if timed {
        eprintln!("frontend_and_lower {}", start.elapsed().as_nanos());
        eprintln!("ssa_values {}", ir.count);
        eprintln!("ssa_blocks {}", ir.blocks.len());
    }
    if backend == "ir" || backend == "both" {
        fs::write(format!("{out}.ssa"), format!("{ir:#?}"))?;
    }
    if backend == "ir" {
        return Ok(());
    }
    let tmp = tempfile::tempdir()?;
    let driver = tmp.path().join("driver.o");
    let runtime: &[u8] = if ir.text {
        include_bytes!(concat!(env!("OUT_DIR"), "/text.o"))
    } else {
        include_bytes!(concat!(env!("OUT_DIR"), "/driver.o"))
    };
    fs::write(&driver, runtime)?;
    let modes: &[&str] = match backend.as_str() {
        "both" => &["clif", "llvm"],
        "clif" => &["clif"],
        "llvm" => &["llvm"],
        _ => return Err(usage.into()),
    };
    for &mode in modes {
        let dest = if backend == "both" {
            format!("{out}.{mode}")
        } else {
            out.clone()
        };
        if Path::new(&dest).exists() {
            return Err(format!("{dest} exists").into());
        }
        let mut link = Command::new("gcc");
        if env::var_os("TRIAL_MOLD").is_some() {
            link.arg("-fuse-ld=mold");
        }
        let obj = tmp.path().join("module.o");
        let emit = std::time::Instant::now();
        if mode == "clif" {
            let (code, text) = clif::emit(&ir)?;
            if backend == "both" {
                fs::write(format!("{out}.clif.txt"), text)?;
            }
            fs::write(&obj, object(&ir, Some(&code)))?;
        } else {
            let text = llvm::emit(&ir);
            if backend == "both" {
                fs::write(format!("{out}.ll"), &text)?;
            }
            let ll = tmp.path().join("kernel.ll");
            let kernel = tmp.path().join("kernel.o");
            fs::write(&ll, text)?;
            if !Command::new("clang")
                .args(["-Wno-override-module", "-march=native", "-O3", "-c"])
                .arg(ll)
                .arg("-o")
                .arg(&kernel)
                .status()?
                .success()
            {
                return Err("clang failed".into());
            }
            link.arg(kernel);
            fs::write(&obj, object(&ir, None))?;
        }
        if timed {
            eprintln!("emit {}", emit.elapsed().as_nanos());
        }
        let linking = std::time::Instant::now();
        link.arg(&driver).arg(obj);
        if ir.text {
            link.arg("-ljson-c");
        }
        if !link.args(["-o", &dest]).status()?.success() {
            return Err("link failed".into());
        }
        if timed {
            eprintln!("link {}", linking.elapsed().as_nanos());
        }
    }
    Ok(())
}
fn main() -> std::process::ExitCode {
    if env::args().nth(1).as_deref() == Some("--batch") {
        // Local benchmark only: re-read and recompile every request. No cache.
        for request in std::io::stdin().lines() {
            let request = request.unwrap();
            match run(request.split('\t').map(str::to_owned)) {
                Ok(()) => println!("ok"),
                Err(e) => {
                    eprintln!("{e}");
                    println!("error")
                }
            }
        }
        return std::process::ExitCode::SUCCESS;
    }
    match run(env::args().skip(1)) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            std::process::ExitCode::FAILURE
        }
    }
}
