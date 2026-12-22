//! Select and call the value primitives used by a generated scalar entry.
use super::super::native::CpuArtifact;
use super::{FailureClass, Kind, RandomOp, TextOp, tables::TableOp};
use std::fmt::Write;

use super::bytes::ByteOp;

pub(super) fn supports_text(op: TextOp) -> bool {
    use TextOp::*;
    match op {
        Encode | Decode | DecodeLossy | ToRunes | FromRunes | RuneIds | Words | Length | Index
        | Slice | Stack | Filter | EqualEach | Sort | SortBy | Reverse | Distinct | IsOk
        | GetOr | ErrorOffset | Json(_) | Schema(_) | Lower | Trim | ScalarOffsets | SliceBytes
        | SplitLiteral | Reduce(_) | RealFromDecimal | ConcatSeq | BadSegmentOffset | Sha256Hex => {
            true
        }
        Random(RandomOp::Derive | RandomOp::Int) => true,
        Table(op) => op != TableOp::SerializeSorted,
        ByteStorage(op) => !matches!(op, ByteOp::Find),
        _ => false,
    }
}

pub(super) fn include_sha256(artifact: &mut CpuArtifact) {
    artifact.include(
        "sha256",
        &["\nmod sha256 {\n", include_str!("sha256.rs"), "\n}\n"],
    );
}

pub(super) fn include_random(artifact: &mut CpuArtifact, enabled: bool, json_input: bool) {
    artifact.rust.push_str("\nmod random {\n");
    if enabled {
        artifact.include(
            "seeded_random",
            &[
                include_str!("../../random.rs"),
                "\nuse crate::scalar as runtime;\nmod operations {\n",
                include_str!("random.rs"),
                "\n}\npub(crate) use operations::{KeyValue, RandomOp};\n",
            ],
        );
    } else {
        artifact.rust.push_str(
            "pub type KeyValue = std::convert::Infallible;\n\
             pub type RandomError = std::convert::Infallible;\n",
        );
    }
    if json_input {
        artifact.rust.push_str(if enabled {
            include_str!("json/native_key.rs")
        } else {
            "pub(crate) fn decode_key(_: &crate::json::native_input::Value) -> Option<KeyValue> { None }\n"
        });
    }
    artifact.rust.push_str("}\n");
}

pub(super) fn include_json(
    artifact: &mut CpuArtifact,
    primitives: bool,
    bytes: bool,
    input: bool,
    extents: bool,
    schema: bool,
) {
    artifact
        .rust
        .push_str("\nuse scalar as runtime;\nmod json {\n");
    if primitives || input || schema {
        artifact.rust.push_str(include_str!("json/lexical.rs"));
        artifact.rust.push_str("\nmod decode {\n");
        artifact.rust.push_str(include_str!("json/decode.rs"));
        artifact.rust.push_str("\n}\n");
    }
    if primitives || schema {
        artifact.rust.push_str("\npub(super) mod quote {\n");
        artifact.rust.push_str(include_str!("json/quote.rs"));
        artifact.rust.push_str("\n}\n");
    }
    if primitives {
        artifact.include(
            "scalar_json_primitives",
            &[
                "\nmod buffer {\n",
                include_str!("json/buffer.rs"),
                "\n}\n",
                include_str!("json/runtime.rs"),
            ],
        );
    } else if bytes {
        artifact.include(
            "scalar_append_buffer",
            &[
                "\nuse super::runtime::Scalar;\npub(super) use buffer::Buffer;\nmod buffer {\n",
                include_str!("json/buffer.rs"),
                "\n}\n",
            ],
        );
    } else {
        artifact
            .rust
            .push_str("pub type Buffer = std::convert::Infallible;\n");
    }
    if input || schema {
        artifact.include(
            if input {
                "scalar_text_input"
            } else {
                "scalar_json_document"
            },
            &[
                "\npub(super) mod native_input {\n",
                include_str!("json/native_input.rs"),
                if input { "\ntyped_arguments!();\n" } else { "" },
                "\n}\n",
            ],
        );
    }
    if input {
        artifact.rust.push_str(
            "pub(crate) use native_input::{ArgumentError, arguments, decode_arguments, parse_arguments};\n",
        );
    }
    if extents {
        artifact.include(
            "scalar_symbolic_extents",
            &[include_str!("json/native_extents.rs")],
        );
    }
    artifact.rust.push_str("\n}\n");
    if bytes {
        artifact.include(
            "scalar_byte_chunks",
            &[
                "\nmod bytes {\nuse crate::shared::Arc;\n",
                include_str!("bytes/runtime.rs"),
                "\n}\n",
            ],
        );
    }
}

pub(super) fn include_tables(artifact: &mut CpuArtifact) {
    artifact.include("scalar_collections", &[
        "\nmod tables {\nuse super::{Kind, Scalar, Arc, check_value, value_ops::linear_items, table_storage::{Key, Table}};\n",
        include_str!("table_runtime.rs"),
        "\n}\n",
    ]);
}

pub(super) fn include_lowercase(artifact: &mut CpuArtifact) {
    use icu_casemap::CaseMapper;
    use icu_locale_core::LanguageIdentifier;
    use icu_properties::{
        CodePointSetData,
        props::{CaseIgnorable, Cased},
    };

    artifact.include(
        "unicode_lowercase",
        &[include_str!("native_lower_runtime.rs")],
    );
    let code = &mut artifact.rust;
    // Bake the interpreter's pinned ICU properties and mappings into the
    // standalone binary; deployment needs neither ICU nor Rust's Unicode data.
    for (name, property) in [
        ("cased", CodePointSetData::new::<Cased>()),
        ("case_ignorable", CodePointSetData::new::<CaseIgnorable>()),
    ] {
        let ranges = property
            .iter_ranges()
            .map(|range| format!("{}..={}", range.start(), range.end()))
            .collect::<Vec<_>>()
            .join(" | ");
        writeln!(
            code,
            "fn {name}(ch: char) -> bool {{ matches!(ch as u32, {ranges}) }}"
        )
        .unwrap();
    }
    code.push_str("fn lowercase_scalar(ch: char) -> Option<&'static str> {\nSome(match ch {\n");
    let mapper = CaseMapper::new();
    for ch in (0..=0x10ffff).filter_map(char::from_u32) {
        let mut buf = [0; 4];
        let original: &str = ch.encode_utf8(&mut buf);
        let lower = mapper.lowercase_to_string(original, &LanguageIdentifier::UNKNOWN);
        if lower != original {
            writeln!(code, "{ch:?} => {lower:?},").unwrap();
        }
    }
    code.push_str("_ => return None,\n})\n}\n");
}

pub(super) fn emit_text(
    code: &mut String,
    op: TextOp,
    src: usize,
    args: [Option<usize>; 2],
    kind: &Kind,
    site: &str,
    class: FailureClass,
) {
    use TextOp::*;
    let arg = || args[0].expect("checked primitive argument");
    let other = || args[1].expect("checked primitive argument");
    let extras = || {
        args.into_iter()
            .flatten()
            .map(|id| format!("v{id}.clone()"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let checked =
        |expr: String| format!("{expr}.map_err(|e| {site}.fail(FailureClass::{class:?}, e))?");
    let expr = match op {
        Index => checked(format!("value_ops::index(&v{src}, &v{})", arg())),
        Slice => checked(format!(
            "value_ops::slice(&v{src}, &v{}, &v{})",
            arg(),
            other()
        )),
        SliceBytes => format!(
            "{{ let Scalar::String(text) = &v{src} else {{ unreachable!() }}; value_ops::slice_bytes(text, &v{}, &v{}) }}",
            arg(),
            other()
        ),
        SplitLiteral => format!(
            "{{ let (Scalar::String(text), Scalar::String(separator)) = (&v{src}, &v{}) else {{ unreachable!() }}; value_ops::split_literal(text, separator) }}",
            arg()
        ),
        Reduce(op) => checked(format!(
            "value_ops::reduce(Binary::{op:?}, &v{src}, &{})",
            kind.rust()
        )),
        RealFromDecimal => format!(
            "{{ let Scalar::String(text) = &v{src} else {{ unreachable!() }}; value_ops::real_from_decimal(text) }}"
        ),
        ScalarOffsets => format!(
            "{{ let Scalar::String(text) = &v{src} else {{ unreachable!() }}; value_ops::byte_offsets(text.char_indices().map(|(at, _)| at), text.len()) }}"
        ),
        Lower => format!(
            "{{ let Scalar::String(text) = &v{src} else {{ unreachable!() }}; Scalar::String(lowercase(text).into()) }}"
        ),
        Trim => format!(
            "{{ let Scalar::String(text) = &v{src} else {{ unreachable!() }}; Scalar::String(text.trim_matches(word_whitespace).into()) }}"
        ),
        ConcatSeq if *kind == Kind::Bytes => checked(format!(
            "{{ let Scalar::Seq(parts) = &v{src} else {{ unreachable!() }}; value_ops::concat_bytes(parts) }}"
        )),
        ConcatSeq => format!(
            "{{ let Scalar::Seq(parts) = &v{src} else {{ unreachable!() }}; value_ops::concat_seq(parts) }}"
        ),
        BadSegmentOffset => format!(
            "Scalar::Option(value_ops::invalid_segment_offset(value_ops::linear_items(&v{}), value_ops::linear_items(&v{src}).len()).map(|index| Scalar::Int(index as i64).into()))",
            arg()
        ),
        Filter => checked(format!("value_ops::filter(&v{}, &v{src})", arg())),
        EqualEach => checked(format!(
            "value_ops::mask(&v{}, &v{src}, PartialEq::eq, dense_volume)",
            arg()
        )),
        Sort => checked(format!("value_ops::sort(&v{src}, &v{src})")),
        SortBy => checked(format!("value_ops::sort(&v{src}, &v{})", arg())),
        Reverse => format!("value_ops::reverse(&v{src})"),
        Distinct => checked(format!("value_ops::distinct(&v{src})")),
        Table(op) => checked(format!(
            "tables::TableOp::{op:?}.apply(&v{src}, [{}].into_iter(), &{})",
            extras(),
            kind.rust()
        )),
        ByteStorage(ByteOp::Pack) => format!("super::bytes::pack(&v{src})"),
        ByteStorage(ByteOp::Unpack) => format!("super::bytes::unpack(&v{src})"),
        ByteStorage(op) => {
            let kernel = match op {
                ByteOp::PushChunk => "push",
                ByteOp::JoinChunks => "join",
                ByteOp::DecodeChunk => "decode",
                ByteOp::Find | ByteOp::Pack | ByteOp::Unpack => {
                    unreachable!("handled or unsupported byte primitive")
                }
            };
            format!("super::bytes::{kernel}(&v{src}, &v{})", arg())
        }
        Json(op) => format!(
            "json::JsonOp::{op:?}.apply(&v{src}, [{}].into_iter())",
            extras()
        ),
        Schema(op) => format!(
            "super::schema::SchemaOp::{op:?}.apply(&v{src}, [{}].into_iter())",
            extras()
        ),
        Encode => format!(
            "{{ let Scalar::String(s) = &v{src} else {{ unreachable!() }}; Scalar::Bytes(s.clone().into()) }}"
        ),
        Decode => format!(
            "{{ let Scalar::Bytes(b) = &v{src} else {{ unreachable!() }}; value_ops::decode_utf8(b) }}"
        ),
        DecodeLossy => format!(
            "{{ let Scalar::Bytes(b) = &v{src} else {{ unreachable!() }}; Scalar::String(String::from_utf8_lossy(b).as_ref().into()) }}"
        ),
        Sha256Hex => format!(
            "{{ let Scalar::Bytes(b) = &v{src} else {{ unreachable!() }}; Scalar::String(super::sha256::sha256_hex(b).into()) }}"
        ),
        Random(op) => checked(format!(
            "super::random::RandomOp::{op:?}.apply(&v{src}, [{}].into_iter())",
            extras()
        )),
        ToRunes => format!(
            "{{ let Scalar::String(s) = &v{src} else {{ unreachable!() }}; Scalar::Seq(s.chars().map(Scalar::Rune).collect()) }}"
        ),
        FromRunes => format!(
            "{{ let Scalar::Seq(runes) = &v{src} else {{ unreachable!() }}; value_ops::from_runes(runes) }}"
        ),
        RuneIds => format!(
            "{{ let (Scalar::String(text), Scalar::String(alphabet)) = (&v{src}, &v{}) else {{ unreachable!() }}; value_ops::rune_ids(text, alphabet) }}",
            arg()
        ),
        IsOk => format!("Scalar::Bool(matches!(v{src}, Scalar::Result(Ok(_))))"),
        GetOr => format!(
            "{{ let Scalar::Result(value) = &v{src} else {{ unreachable!() }}; value.as_deref().unwrap_or(&v{}).clone() }}",
            arg()
        ),
        ErrorOffset => checked(format!("value_ops::utf8_error_offset(&v{src})")),
        _ => unreachable!("unsupported or separately lowered text primitive"),
    };
    code.push_str(&expr);
}
