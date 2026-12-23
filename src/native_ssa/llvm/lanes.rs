//! Lanes of rows without a call, as functions that LLVM always inlines.
//! `LaneAccess` lists the helpers that they replace, and
//! `runtime/native_cpu/rows_v1.rs` describes the storage.
use super::super::{
    bytes::{ENCODE, GET},
    rows::{LaneAccess, NESTED_HEADER, ROOT_HEADER, releases_buffer},
};
use std::fmt::Write;

/// The function to call for a declared symbol.
pub(super) fn callee(symbol: &str) -> String {
    if releases_buffer(symbol) {
        format!("{symbol}.unless_empty")
    } else {
        symbol.into()
    }
}

/// Declare a runtime helper, or define what replaces it.
pub(super) fn declare(ir: &mut String, symbol: &str) {
    let define = |ir: &mut String, name: &str| {
        writeln!(
            ir,
            "define internal i32 @{name}(ptr %args, ptr %out, ptr %failure) alwaysinline {{"
        )
        .unwrap();
        // The address and the length of the first argument.
        ir.push_str("  %count.ptr = getelementptr i64, ptr %args, i64 1\n");
        ir.push_str("  %count = load i64, ptr %count.ptr, align 8\n");
    };
    if symbol == ENCODE {
        define(ir, symbol);
        ir.push_str(
            "  %address = load i64, ptr %args, align 8
  %empty = icmp eq i64 %count, 0
  %found = select i1 %empty, i64 0, i64 %address
  store i64 %found, ptr %out, align 8
  %out.1 = getelementptr i64, ptr %out, i64 1
  store i64 %count, ptr %out.1, align 8
  ret i32 0
}
",
        );
        return;
    }
    if symbol == GET {
        define(ir, symbol);
        ir.push_str(
            "  %bytes = load ptr, ptr %args, align 8
  %at.ptr = getelementptr i64, ptr %args, i64 2
  %at = load i64, ptr %at.ptr, align 8
  %held = icmp ult i64 %at, %count
  %flag = zext i1 %held to i64
  %flag.ptr = getelementptr i64, ptr %out, i64 1
  store i64 %flag, ptr %flag.ptr, align 8
  br i1 %held, label %inside, label %outside
inside:
  %byte.ptr = getelementptr i8, ptr %bytes, i64 %at
  %byte = load i8, ptr %byte.ptr, align 1
  %word = zext i8 %byte to i64
  store i64 %word, ptr %out, align 8
  ret i32 0
outside:
  store i64 0, ptr %out, align 8
  ret i32 0
}
",
        );
        return;
    }
    let Some(access) = LaneAccess::of(symbol) else {
        writeln!(ir, "declare i32 @{symbol}(ptr, ptr, ptr)").unwrap();
        if releases_buffer(symbol) {
            define(ir, &callee(symbol));
            write!(
                ir,
                "  %empty = icmp eq i64 %count, 0
  br i1 %empty, label %done, label %release
release:
  %status = call i32 @{symbol}(ptr %args, ptr %out, ptr %failure)
  ret i32 %status
done:
  ret i32 0
}}
"
            )
            .unwrap();
        }
        return;
    };
    define(ir, symbol);
    let store = access == LaneAccess::Store;
    let flag = match access {
        LaneAccess::Store => 0,
        LaneAccess::Word => 1,
        LaneAccess::Text | LaneAccess::Collection => 2,
    };
    ir.push_str("  %block = load ptr, ptr %args, align 8\n");
    for (name, word) in [
        ("row", 2),
        ("width", 4 + usize::from(store)),
        ("at", 5 + usize::from(store)),
    ] {
        writeln!(
            ir,
            "  %{name}.ptr = getelementptr i64, ptr %args, i64 {word}
  %{name} = load i64, ptr %{name}.ptr, align 8"
        )
        .unwrap();
    }
    for word in 0..flag {
        writeln!(
            ir,
            "  %out.{word} = getelementptr i64, ptr %out, i64 {word}
  store i64 0, ptr %out.{word}, align 8"
        )
        .unwrap();
    }
    write!(
        ir,
        "  %held = icmp ult i64 %row, %count
  %flag = zext i1 %held to i64
  %flag.ptr = getelementptr i64, ptr %out, i64 {flag}
  store i64 %flag, ptr %flag.ptr, align 8
  br i1 %held, label %inside, label %done
inside:
  %start = mul i64 %row, %width
  %word = add i64 %start, %at
"
    )
    .unwrap();
    if store {
        write!(
            ir,
            "  %cells = getelementptr i8, ptr %block, i64 {ROOT_HEADER}
  %cell = getelementptr i64, ptr %cells, i64 %word
  %value.ptr = getelementptr i64, ptr %args, i64 4
  %value = load i64, ptr %value.ptr, align 8
  store i64 %value, ptr %cell, align 8
"
        )
        .unwrap();
    } else {
        write!(
            ir,
            "  %schema = load i64, ptr %block, align 8
  %nested = icmp slt i64 %schema, 0
  %header = select i1 %nested, i64 {NESTED_HEADER}, i64 {ROOT_HEADER}
  %cells = getelementptr i8, ptr %block, i64 %header
  %cell = getelementptr i64, ptr %cells, i64 %word
  %first = load i64, ptr %cell, align 8
"
        )
        .unwrap();
        if access == LaneAccess::Word {
            ir.push_str("  store i64 %first, ptr %out.0, align 8\n");
        } else {
            // A nested block holds its distance from the arena. The top bit
            // of the first word marks the address of a separate allocation.
            ir.push_str(
                "  %length.ptr = getelementptr i64, ptr %cell, i64 1
  %length = load i64, ptr %length.ptr, align 8
  %place.ptr = getelementptr i64, ptr %block, i64 1
  %place = load i64, ptr %place.ptr, align 8
  %block.word = ptrtoint ptr %block to i64
  %back = sub i64 %block.word, %place
  %arena = select i1 %nested, i64 %back, i64 %place
  %within = add i64 %arena, %first
",
            );
            ir.push_str(if access == LaneAccess::Text {
                "  %address = add i64 %within, 0\n"
            } else {
                "  %own = and i64 %first, 9223372036854775807
  %apart = icmp slt i64 %first, 0
  %address = select i1 %apart, i64 %own, i64 %within
"
            });
            ir.push_str(
                "  %none = icmp eq i64 %length, 0
  %found = select i1 %none, i64 0, i64 %address
  store i64 %found, ptr %out.0, align 8
  store i64 %length, ptr %out.1, align 8
",
            );
        }
    }
    ir.push_str("  br label %done\ndone:\n  ret i32 0\n}\n");
}
