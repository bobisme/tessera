//! Select and call the value primitives used by a generated scalar entry.
use super::super::native::CpuArtifact;
use super::{FailureClass, Kind, TextOp, tables::TableOp};

pub(super) fn supports_text(op: TextOp) -> bool {
    use TextOp::*;
    match op {
        Encode | Decode | DecodeLossy | ToRunes | FromRunes | RuneIds | Words | Length | Index
        | Slice | Stack | Filter | EqualEach | Sort | SortBy | Distinct | IsOk | GetOr
        | ErrorOffset | Json(_) | Trim | ScalarOffsets | SliceBytes | SplitLiteral | ConcatSeq => {
            true
        }
        Table(op) => op != TableOp::SerializeSorted,
        _ => false,
    }
}

pub(super) fn include_json(
    artifact: &mut CpuArtifact,
    primitives: bool,
    input: bool,
    extents: bool,
) {
    artifact
        .rust
        .push_str("\nuse scalar as runtime;\nmod json {\n");
    if primitives || input {
        artifact.rust.push_str(include_str!("json/lexical.rs"));
        artifact.rust.push_str("\nmod decode {\n");
        artifact.rust.push_str(include_str!("json/decode.rs"));
        artifact.rust.push_str("\n}\n");
    }
    if primitives {
        artifact.include(
            "scalar_json_primitives",
            &[
                "\nmod buffer {\n",
                include_str!("json/buffer.rs"),
                "\n}\nmod quote {\n",
                include_str!("json/quote.rs"),
                "\n}\n",
                include_str!("json/runtime.rs"),
            ],
        );
    } else {
        artifact
            .rust
            .push_str("pub type Buffer = std::convert::Infallible;\n");
    }
    if input {
        artifact.include(
            "scalar_text_input",
            &[
                "\nmod native_input {\n",
                include_str!("json/native_input.rs"),
                "\ntyped_arguments!();\n}\npub(crate) use native_input::{arguments, decode_arguments, parse_arguments};\n",
            ],
        );
    }
    if extents {
        artifact.include(
            "scalar_symbolic_extents",
            &[include_str!("json/native_extents.rs")],
        );
    }
    artifact.rust.push_str("\n}\n");
}

pub(super) fn include_tables(artifact: &mut CpuArtifact) {
    artifact.include("scalar_collections", &[
        "\nmod tables {\nuse super::{Kind, Scalar, Arc, check_value, value_ops::linear_items, table_storage::{Key, Table}};\n",
        include_str!("table_runtime.rs"),
        "\n}\n",
    ]);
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
        ScalarOffsets => format!(
            "{{ let Scalar::String(text) = &v{src} else {{ unreachable!() }}; value_ops::byte_offsets(text.char_indices().map(|(at, _)| at), text.len()) }}"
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
        Filter => checked(format!("value_ops::filter(&v{}, &v{src})", arg())),
        EqualEach => checked(format!(
            "value_ops::mask(&v{}, &v{src}, PartialEq::eq, dense_volume)",
            arg()
        )),
        Sort => checked(format!("value_ops::sort(&v{src}, &v{src})")),
        SortBy => checked(format!("value_ops::sort(&v{src}, &v{})", arg())),
        Distinct => checked(format!("value_ops::distinct(&v{src})")),
        Table(op) => checked(format!(
            "tables::TableOp::{op:?}.apply(&v{src}, [{}].into_iter(), &{})",
            extras(),
            kind.rust()
        )),
        Json(op) => format!(
            "json::JsonOp::{op:?}.apply(&v{src}, [{}].into_iter())",
            extras()
        ),
        Encode => format!(
            "{{ let Scalar::String(s) = &v{src} else {{ unreachable!() }}; Scalar::Bytes(s.as_bytes().into()) }}"
        ),
        Decode => format!(
            "{{ let Scalar::Bytes(b) = &v{src} else {{ unreachable!() }}; value_ops::decode_utf8(b) }}"
        ),
        DecodeLossy => format!(
            "{{ let Scalar::Bytes(b) = &v{src} else {{ unreachable!() }}; Scalar::String(String::from_utf8_lossy(b).as_ref().into()) }}"
        ),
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
