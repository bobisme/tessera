//! Divide a launcher into pieces that a program can leave out (bn-2ze29).
//!
//! An image is linked before any program exists, so it has every function of
//! the runtime. Here each section of the launcher object gets its *owners*: the
//! groups of functions through which a program can reach it, or everybody.
//! Code and constants with equal owners become one piece, an output section
//! `tessera.code.OWNERS` or `tessera.rodata.OWNERS`. `--linker builtin` leaves
//! out the pages of pieces whose owners a program does not use. No address
//! changes, so nothing is linked again.
//!
//! What makes this safe is one rule, which `check` tests on every reference:
//! whoever has a section also has what it refers to.
use object::{
    LittleEndian as LE,
    elf::{self, FileHeader64, Rela64, SectionHeader64, Sym64},
    endian::{U32, U64},
    pod::{bytes_of, slice_from_bytes},
    read::elf::{FileHeader, SectionHeader, Sym},
};
use std::{collections::BTreeMap, fmt::Write};

/// Functions that programs use together. A program that calls one of a group
/// keeps what all of them need. A new function needs a place here, and a new
/// group one in [`TYPICAL`]. The order of the groups has no effect on sizes.
pub(crate) const GROUPS: &[(&str, &[&str])] = &[
    (
        "schema codecs",
        &["nc_schema_read_v1", "nc_schema_print_v1"],
    ),
    ("scalar form", &["tessera_launcher_form_scalar_v1"]),
    ("array form", &["tessera_launcher_form_arrays_v1"]),
    ("flat form", &["tessera_launcher_form_flat_v1"]),
    (
        "snapshots",
        &[
            "nc_snapshot_i64_v1",
            "nc_snapshot_bool_v1",
            "nc_snapshot_f32_v1",
            "nc_snapshot_f64_v1",
        ],
    ),
    (
        "sequences and tables",
        &[
            "nc_seq_i64_alloc_v1",
            "nc_seq_i64_copy_v1",
            "nc_seq_i64_release_v1",
            "nc_seq_i64_extend_v1",
            "nc_seq_i64_same_v1",
            "nc_table_i64_pair_v1",
            "nc_rows_alloc_v1",
            "nc_rows_copy_v1",
            "nc_rows_release_v1",
            "nc_rows_text_v1",
            "nc_rows_word_v1",
            "nc_rows_set_text_v1",
            "nc_rows_grow_v1",
            "nc_rows_set_word_v1",
            "nc_rows_table_v1",
            "nc_rows_change_v1",
            "nc_rows_find_v1",
            "nc_rows_equal_v1",
            "nc_rows_slice_v1",
            "nc_rows_set_f64_v1",
            "nc_rows_span_v1",
            "nc_rows_f32_v1",
            "nc_rows_f64_v1",
            "nc_rows_set_span_v1",
            "nc_rows_set_f32_v1",
            "nc_rows_remove_v1",
            "nc_rows_flatten_v1",
            "nc_rows_flatten_span_v1",
            "nc_rows_make_v1",
            "nc_rows_child_v1",
            "nc_rows_set_child_v1",
            "nc_rows_extend_v1",
            "nc_rows_place_v1",
            "nc_rows_swap_v1",
            "nc_rows_swap_span_v1",
            "nc_rows_bytes_v1",
            "nc_rows_set_bytes_v1",
            "nc_rows_from_i64_v1",
            "nc_rows_to_i64_v1",
            "nc_rows_concat_v1",
            "nc_rows_same_v1",
        ],
    ),
    (
        "arrays of floats",
        &[
            "nc_cells_f64_v1",
            "nc_cells_release_f64_v1",
            "nc_rows_to_f64_v1",
            "nc_rows_from_f64_v1",
            "nc_cells_f32_v1",
            "nc_cells_release_f32_v1",
            "nc_rows_to_f32_v1",
            "nc_rows_from_f32_v1",
        ],
    ),
    (
        "matrix products",
        &[
            "nc_array_product_i64_v1",
            "nc_array_product_f64_v1",
            "nc_array_product_f32_v1",
        ],
    ),
    (
        "sort and group",
        &[
            "nc_rows_order_v1",
            "nc_rows_order_span_v1",
            "nc_rows_pick_v1",
            "nc_rows_pick_span_v1",
            "nc_rows_reorder_v1",
            "nc_rows_sort_v1",
            "nc_rows_sort_span_v1",
            "nc_rows_group_v1",
            "nc_rows_group_i64_v1",
            "nc_rows_filter_v1",
            "nc_rows_sorted_v1",
        ],
    ),
    (
        "joins",
        &[
            "nc_rows_match_v1",
            "nc_rows_match_left_i64_v1",
            "nc_rows_match_right_i64_v1",
            "nc_rows_match_i64_v1",
        ],
    ),
    (
        "composite keys",
        &[
            "nc_rows_find_key_v1",
            "nc_rows_seek_key_v1",
            "nc_rows_same_deep_v1",
            "nc_rows_equal_deep_v1",
            "nc_rows_place_key_v1",
            "nc_rows_remove_key_v1",
            "nc_rows_index_v1",
            "nc_rows_index_span_v1",
            "nc_rows_count_v1",
            "nc_rows_count_span_v1",
            "nc_rows_distinct_v1",
            "nc_rows_distinct_span_v1",
            "nc_rows_items_v1",
        ],
    ),
    (
        "words and frequencies",
        &[
            "nc_rows_frequencies_v1",
            "nc_rows_frequencies_i64_v1",
            "nc_rows_rune_frequencies_v1",
            "nc_rows_runes_v1",
            "nc_rows_words_v1",
        ],
    ),
    (
        "texts",
        &[
            "nc_utf8_len_v1",
            "nc_utf8_slice_v1",
            "nc_utf8_split_count_v1",
            "nc_utf8_copy_v1",
            "nc_utf8_release_v1",
            "nc_utf8_extend_v1",
            "nc_utf8_compare_v1",
            "nc_utf8_trim_v1",
            "nc_utf8_offsets_v1",
            "nc_rows_split_v1",
            "nc_rows_join_v1",
            "nc_rows_replace_v1",
            "nc_rows_set_replaced_v1",
            "nc_rows_from_runes_v1",
        ],
    ),
    ("lower case", &["nc_unicode_lower_v1"]),
    ("upper case", &["nc_unicode_upper_v1"]),
    ("letters", &["nc_unicode_is_letter_v1"]),
    ("upper case letters", &["nc_unicode_is_upper_v1"]),
    ("lower case letters", &["nc_unicode_is_lower_v1"]),
    ("white space", &["nc_unicode_is_space_v1"]),
    ("normalization", &["nc_unicode_normalize_v1"]),
    (
        "graphemes",
        &["nc_unicode_grapheme_offsets_v1", "nc_unicode_graphemes_v1"],
    ),
    (
        "numbers and texts",
        &[
            "nc_utf8_to_f64_v1",
            "nc_rows_format_i64_v1",
            "nc_rows_format_bool_v1",
            "nc_rows_format_rune_v1",
            "nc_rows_format_f32_v1",
            "nc_rows_format_f64_v1",
        ],
    ),
    ("values as text", &["nc_rows_show_v1"]),
    ("sorted JSON", &["nc_rows_json_v1"]),
    (
        "bytes",
        &[
            "nc_bytes_copy_v1",
            "nc_bytes_release_v1",
            "nc_bytes_same_v1",
            "nc_bytes_encode_v1",
            "nc_bytes_decode_v1",
            "nc_bytes_decode_chunk_v1",
            "nc_bytes_decode_lossy_v1",
            "nc_bytes_get_v1",
            "nc_bytes_slice_v1",
            "nc_bytes_rune_v1",
            "nc_bytes_extend_v1",
            "nc_bytes_find_v1",
            "nc_rows_join_bytes_v1",
            "nc_rows_to_bytes_v1",
            "nc_rows_from_bytes_v1",
        ],
    ),
    (
        "JSON",
        &["nc_json_look_v1", "nc_json_token_v1", "nc_json_quote_v1"],
    ),
    ("sha256", &["nc_bytes_sha256_v1"]),
    (
        "recursion",
        &[
            "nc_recursion_ready_v1",
            "nc_recursion_room_v1",
            "nc_recursion_enter_v1",
        ],
    ),
    ("timestamp texts", &["nc_timestamp_text_v1"]),
    (
        "random keys",
        &[
            "nc_random_derive_int_v1",
            "nc_random_derive_text_v1",
            "nc_random_int_v1",
            "nc_random_key_v1",
            "nc_random_split_v1",
            "nc_random_unit_v1",
            "nc_random_save_v1",
            "nc_random_restore_v1",
        ],
    ),
    (
        "effects",
        &[
            "nc_effect_text_v1",
            "nc_effect_control_v1",
            "nc_effect_text_word_v1",
            "nc_effect_text_bytes_v1",
            "nc_effect_bytes_v1",
            "nc_effect_args_v1",
            "nc_effect_chunks_v1",
            "nc_effect_counts_v1",
            "nc_effect_own_text_v1",
            "nc_effect_decode_v1",
            "nc_effect_error_text_v1",
            "nc_effect_show_v1",
        ],
    ),
    (
        "tasks",
        &["nc_task_give_v1", "nc_task_take_v1", "nc_task_rights_v1"],
    ),
    ("sockets", &["nc_net_read_v1", "nc_net_write_v1"]),
    (
        "HTTP serving",
        &["nc_http_receive_v1", "nc_http_respond_v1"],
    ),
    ("host names", &["nc_net_resolve_v1"]),
    ("HTTP requests", &["nc_http_get_v1"]),
    (
        "signals and brackets",
        &["tessera_launcher_form_flat_stop_v1", "nc_task_outcome_v1"],
    ),
    (
        "serve loops",
        &["nc_task_serve_v1", "nc_task_request_stop_v1"],
    ),
    ("standard input", &["nc_stdin_text_v1", "nc_stdin_bytes_v1"]),
    ("environment", &["nc_env_get_v1"]),
    ("bench form", &["tessera_launcher_form_bench_v1"]),
    ("plain file writes", &["nc_fs_write_text_v1"]),
    ("renames", &["nc_fs_rename_v1"]),
    ("regular expressions", &["nc_regex_spans_v1"]),
    (
        "system seeds",
        &["nc_random_system_v1", "nc_random_refused_v1"],
    ),
    ("arc cosine", &["nc_f64_acos_v1"]),
    ("arc sine", &["nc_f64_asin_v1"]),
    ("arc tangent", &["nc_f64_atan_v1"]),
    ("angle of a point", &["nc_f64_atan2_v1"]),
    ("cosine", &["nc_f64_cos_v1"]),
    ("sine", &["nc_f64_sin_v1"]),
    ("tangent", &["nc_f64_tan_v1"]),
    ("exponential", &["nc_f64_exp_v1"]),
    ("logarithm", &["nc_f64_ln_v1"]),
    ("logarithm to 2", &["nc_f64_log2_v1"]),
    ("logarithm to 10", &["nc_f64_log10_v1"]),
    ("power", &["nc_f64_power_v1"]),
    ("hyperbolic tangent", &["nc_f64_tanh_v1"]),
    ("remainder of F64", &["nc_f64_remainder_v1"]),
    ("path text", &["nc_path_join_v1", "nc_path_display_v1"]),
];

/// Groups that typical programs use together, and about how many of 50 do. A
/// program leaves out whole pages, so what the same programs need should lie
/// together: this decides the order of the pieces ([`order`]).
///
/// **When you add a group,** name it in a set here, or the distribution stops.
/// Copy the set of a program that uses it, with a weight of one, or add it to a
/// set whose programs mostly use it. The sets need not be complete. Then build all
/// programs of the repository before and after: if one grows by more than two
/// pages, its set is missing.
///
/// The counts are those of the programs of this repository on 2026-12-25. An
/// order made from half of them was as good for the other half (`bn-2nk61`).
const TYPICAL: &[(u32, &[&str])] = &[
    (4, &["scalar form"]),
    (14, &["array form"]),
    (1, &["array form", "snapshots"]),
    (18, &["flat form"]),
    (8, &["flat form", "texts"]),
    (2, &["flat form", "bytes"]),
    (16, &["flat form", "sequences and tables"]),
    (12, &["flat form", "sequences and tables", "texts"]),
    (3, &["flat form", "sequences and tables", "texts", "bytes"]),
    (
        3,
        &[
            "flat form",
            "sequences and tables",
            "texts",
            "numbers and texts",
        ],
    ),
    (
        1,
        &["flat form", "sequences and tables", "arrays of floats"],
    ),
    (1, &["flat form", "sequences and tables", "matrix products"]),
    (
        2,
        &[
            "flat form",
            "sequences and tables",
            "texts",
            "bytes",
            "sort and group",
        ],
    ),
    (
        2,
        &[
            "flat form",
            "sequences and tables",
            "texts",
            "bytes",
            "words and frequencies",
        ],
    ),
    (
        2,
        &[
            "flat form",
            "sequences and tables",
            "texts",
            "bytes",
            "numbers and texts",
            "sort and group",
            "JSON",
        ],
    ),
    (
        2,
        &[
            "flat form",
            "sequences and tables",
            "texts",
            "bytes",
            "numbers and texts",
            "words and frequencies",
        ],
    ),
    (
        1,
        &[
            "flat form",
            "sequences and tables",
            "texts",
            "words and frequencies",
            "lower case",
        ],
    ),
    (
        1,
        &[
            "flat form",
            "sequences and tables",
            "texts",
            "bytes",
            "lower case",
            "upper case",
            "letters",
            "upper case letters",
            "lower case letters",
            "white space",
        ],
    ),
    (
        1,
        &[
            "flat form",
            "sequences and tables",
            "texts",
            "graphemes",
            "normalization",
        ],
    ),
    (
        1,
        &[
            "flat form",
            "sequences and tables",
            "sort and group",
            "composite keys",
            "joins",
        ],
    ),
    (
        1,
        &[
            "flat form",
            "sequences and tables",
            "texts",
            "values as text",
        ],
    ),
    (
        1,
        &["flat form", "sequences and tables", "texts", "sorted JSON"],
    ),
    (
        1,
        &[
            "flat form",
            "sequences and tables",
            "texts",
            "schema codecs",
        ],
    ),
    (
        1,
        &[
            "flat form",
            "sequences and tables",
            "bytes",
            "sha256",
            "random keys",
            "timestamp texts",
        ],
    ),
    (
        1,
        &["flat form", "sequences and tables", "texts", "recursion"],
    ),
    (
        1,
        &[
            "flat form",
            "sequences and tables",
            "numbers and texts",
            "sine",
            "cosine",
            "tangent",
            "arc sine",
            "arc cosine",
            "arc tangent",
            "angle of a point",
            "remainder of F64",
        ],
    ),
    (
        1,
        &[
            "flat form",
            "sequences and tables",
            "numbers and texts",
            "exponential",
            "logarithm",
            "logarithm to 2",
            "logarithm to 10",
            "power",
            "hyperbolic tangent",
        ],
    ),
    // Only `tessera bench` makes such programs, and nobody ships them. Without a
    // weight, they do not decide the order.
    (0, &["bench form"]),
    (4, &["flat form", "effects"]),
    (3, &["flat form", "texts", "effects"]),
    (
        3,
        &["flat form", "sequences and tables", "texts", "effects"],
    ),
    (1, &["flat form", "bytes", "effects"]),
    (
        3,
        &["flat form", "sequences and tables", "effects", "tasks"],
    ),
    (
        3,
        &[
            "flat form",
            "sequences and tables",
            "texts",
            "numbers and texts",
            "effects",
            "tasks",
        ],
    ),
    (
        1,
        &[
            "flat form",
            "sequences and tables",
            "effects",
            "tasks",
            "signals and brackets",
        ],
    ),
    (
        1,
        &[
            "flat form",
            "sequences and tables",
            "effects",
            "tasks",
            "signals and brackets",
            "serve loops",
        ],
    ),
    (
        1,
        &[
            "flat form",
            "sequences and tables",
            "texts",
            "effects",
            "sockets",
        ],
    ),
    (
        1,
        &[
            "flat form",
            "sequences and tables",
            "texts",
            "effects",
            "HTTP serving",
        ],
    ),
    (
        1,
        &[
            "flat form",
            "sequences and tables",
            "texts",
            "effects",
            "host names",
        ],
    ),
    (
        1,
        &[
            "flat form",
            "sequences and tables",
            "texts",
            "effects",
            "HTTP requests",
        ],
    ),
    (
        1,
        &[
            "flat form",
            "sequences and tables",
            "texts",
            "effects",
            "standard input",
        ],
    ),
    (
        1,
        &[
            "flat form",
            "sequences and tables",
            "texts",
            "effects",
            "environment",
        ],
    ),
    (
        1,
        &[
            "flat form",
            "sequences and tables",
            "texts",
            "effects",
            "plain file writes",
        ],
    ),
    (
        1,
        &[
            "flat form",
            "sequences and tables",
            "texts",
            "effects",
            "renames",
        ],
    ),
    (
        3,
        &[
            "flat form",
            "sequences and tables",
            "texts",
            "recursion",
            "regular expressions",
        ],
    ),
    (
        1,
        &[
            "flat form",
            "sequences and tables",
            "texts",
            "recursion",
            "effects",
            "regular expressions",
        ],
    ),
    (
        1,
        &[
            "flat form",
            "sequences and tables",
            "texts",
            "effects",
            "system seeds",
        ],
    ),
    (
        1,
        &[
            "flat form",
            "sequences and tables",
            "texts",
            "effects",
            "path text",
        ],
    ),
];
/// A program that uses such a group has another launcher than one that does not.
/// The first one that a launcher offers decides.
const DECIDING: [&str; 2] = ["regular expressions", "effects"];

/// Groups as bits. `Groups` in `src/native_link_finish.rs` reads them.
type Owners = u64;
/// The last bit would make [`EVERYBODY`] ambiguous.
const _: () = assert!(GROUPS.len() < Owners::BITS as usize);
const EVERYBODY: Owners = Owners::MAX;

/// What programs start from, or the loader, the C library or an unwinder does.
const START: &[&str] = &["main", "rust_eh_personality", "DW.ref.rust_eh_personality"];

struct Launcher<'a> {
    header: &'a FileHeader64<LE>,
    sections: &'a [SectionHeader64<LE>],
    names: Vec<&'a [u8]>,
    /// Section by global function.
    defined: BTreeMap<&'a str, usize>,
    /// What each loaded section refers to.
    references: Vec<Vec<usize>>,
}

fn string(table: &[u8], at: u32) -> &[u8] {
    let rest = table.get(at as usize..).unwrap_or_default();
    rest.split(|&byte| byte == 0).next().unwrap_or_default()
}

/// Unwinding tables name every function, but nothing runs because of them. An
/// unwinder looks up the functions that are running, and those are there. Tables
/// of landing pads are not even read: launchers abort on a panic.
fn unwinding(name: &[u8]) -> bool {
    name.starts_with(b".eh_frame") || name.starts_with(b".gcc_except_table")
}

impl<'a> Launcher<'a> {
    fn parse(data: &'a [u8]) -> Result<Self, String> {
        let bad = |e: object::Error| format!("launcher object: {e}");
        let header = FileHeader64::<LE>::parse(data).map_err(bad)?;
        let sections = header.section_headers(LE, data).map_err(bad)?;
        // Symbols name such sections elsewhere, and a reference would be missed.
        if sections.len() >= usize::from(elf::SHN_LORESERVE) {
            return Err("launcher object: too many sections".to_owned());
        }
        let contents = |section: &SectionHeader64<LE>| section.data(LE, data).map_err(bad);
        let texts = contents(&sections[usize::from(header.e_shstrndx(LE))])?;
        let names: Vec<_> = sections
            .iter()
            .map(|section| string(texts, section.sh_name(LE)))
            .collect();
        let table = sections.iter().find(|s| s.sh_type(LE) == elf::SHT_SYMTAB);
        let table = table.ok_or("launcher object: no symbols")?;
        let strings = contents(&sections[table.sh_link(LE) as usize])?;
        let symbols = contents(table)?;
        let symbols =
            slice_from_bytes::<Sym64<LE>>(symbols, symbols.len() / size_of::<Sym64<LE>>())
                .map_err(|()| "launcher object: symbols")?
                .0;
        let home = |symbol: &Sym64<LE>| {
            let section = symbol.st_shndx(LE);
            (section != elf::SHN_UNDEF && section < elf::SHN_LORESERVE)
                .then_some(usize::from(section))
        };
        let mut defined = BTreeMap::new();
        for symbol in symbols {
            if symbol.st_bind() != elf::STB_LOCAL
                && let Some(section) = home(symbol)
                && let Ok(name) = std::str::from_utf8(string(strings, symbol.st_name(LE)))
            {
                defined.insert(name, section);
            }
        }
        let mut references = vec![Vec::new(); sections.len()];
        for section in sections.iter().filter(|s| s.sh_type(LE) == elf::SHT_RELA) {
            let from = section.sh_info(LE) as usize;
            let loaded = sections[from].sh_flags(LE) & u64::from(elf::SHF_ALLOC) != 0;
            if !loaded || unwinding(names[from]) {
                continue;
            }
            let entries = contents(section)?;
            let entries =
                slice_from_bytes::<Rela64<LE>>(entries, entries.len() / size_of::<Rela64<LE>>())
                    .map_err(|()| "launcher object: relocations")?
                    .0;
            for entry in entries {
                let symbol = symbols.get(entry.r_sym(LE, false) as usize);
                references[from].extend(symbol.and_then(home));
            }
        }
        Ok(Self {
            header,
            sections,
            names,
            defined,
            references,
        })
    }

    /// What runs in every program, also without a call from `main`.
    fn start(&self) -> Vec<usize> {
        let arrays = [
            elf::SHT_INIT_ARRAY,
            elf::SHT_FINI_ARRAY,
            elf::SHT_PREINIT_ARRAY,
        ];
        let named = START.iter().filter_map(|name| self.defined.get(name));
        let listed = self.sections.iter().enumerate().filter(|(_, section)| {
            let kept = section.sh_flags(LE) & u64::from(elf::SHF_GNU_RETAIN) != 0;
            kept || arrays.contains(&section.sh_type(LE))
        });
        named
            .copied()
            .chain(listed.map(|(index, _)| index))
            .collect()
    }

    /// The groups of the functions that programs call.
    fn callable(&self) -> Result<Vec<(&'a str, Owners, usize)>, String> {
        let programs =
            |name: &str| name.starts_with("nc_") || name.starts_with("tessera_launcher_form_");
        let functions = self.defined.iter().filter(|(name, _)| programs(name));
        functions
            .map(|(&name, &section)| {
                let mut groups = GROUPS.iter().map(|(_, names)| names);
                let group = groups.position(|names| names.contains(&name));
                let group = group.ok_or_else(|| {
                    format!("{name} is in no group; add it to GROUPS in build_pieces.rs")
                })?;
                Ok((name, 1 << group, section))
            })
            .collect()
    }

    /// Who can reach each section. 0: nobody, so a linker drops it.
    fn owners(&self) -> Result<Vec<Owners>, String> {
        let mut owners = vec![0; self.sections.len()];
        let mut spread = |roots: Vec<usize>, group: Owners| {
            let mut waiting = roots;
            while let Some(at) = waiting.pop() {
                if owners[at] & group != group {
                    owners[at] |= group;
                    waiting.extend(&self.references[at]);
                }
            }
        };
        spread(self.start(), EVERYBODY);
        for (_, group, section) in self.callable()? {
            spread(vec![section], group);
        }
        Ok(owners)
    }

    /// The rule. It does not depend on how the owners were found.
    fn check(&self, owners: &[Owners]) -> Result<(), String> {
        let name = |at: usize| String::from_utf8_lossy(self.names[at]).into_owned();
        for at in self.start() {
            if owners[at] != EVERYBODY {
                return Err(format!("{} runs in every program", name(at)));
            }
        }
        for (function, group, section) in self.callable()? {
            if owners[section] & group == 0 {
                return Err(format!("{function} is missing where it is used"));
            }
        }
        for (from, references) in self.references.iter().enumerate() {
            for &to in references {
                // A build without --symbols leaves out every table.
                if unwinding(self.names[to]) {
                    return Err(format!(
                        "{} refers to the unwinding table {}, which programs leave out",
                        name(from),
                        name(to)
                    ));
                }
                if owners[from] & !owners[to] != 0 {
                    return Err(format!(
                        "{} refers to {}, which some of its programs leave out",
                        name(from),
                        name(to)
                    ));
                }
            }
        }
        Ok(())
    }

    /// The name of the piece that a section belongs to.
    fn piece(&self, at: usize, owners: Owners) -> Option<String> {
        let (section, name) = (&self.sections[at], self.names[at]);
        let flags = section.sh_flags(LE);
        // Everything else, such as constants that a linker merges, stays.
        let plain = flags & !u64::from(elf::SHF_EXECINSTR) == u64::from(elf::SHF_ALLOC);
        let whole = owners == EVERYBODY || owners == 0;
        if !plain || whole || section.sh_type(LE) != elf::SHT_PROGBITS || unwinding(name) {
            return None;
        }
        let code = flags & u64::from(elf::SHF_EXECINSTR) != 0;
        let kind = if code { "code" } else { "rodata" };
        Some(format!("tessera.{kind}.{owners:08x}"))
    }
}

/// The weights and groups of the typical programs that have this launcher, which
/// offers the groups `offered`.
fn typical(offered: Owners) -> Result<Vec<(u32, Owners)>, String> {
    let bit = |name: &str| {
        let group = GROUPS.iter().position(|(group, _)| *group == name);
        let group = group.ok_or_else(|| {
            format!("TYPICAL in build_pieces.rs names {name:?}, which is no group")
        })?;
        Ok::<_, String>(1 << group)
    };
    let mut sets = Vec::new();
    for (weight, names) in TYPICAL {
        let mut set = 0;
        for name in *names {
            set |= bit(name)?;
        }
        sets.push((*weight, set));
    }
    let named = sets.iter().fold(0, |all, (_, set)| all | set);
    let missing = (0..GROUPS.len()).find(|group| named & 1 << group == 0);
    if let Some(group) = missing {
        return Err(format!(
            "the group {:?} is in no typical set; add it to TYPICAL in build_pieces.rs",
            GROUPS[group].0
        ));
    }
    let [regex, effects] = [bit(DECIDING[0])?, bit(DECIDING[1])?];
    let decides = if regex & offered != 0 { regex } else { effects };
    sets.retain(|(_, set)| set & !offered == 0 && set & decides == offered & decides);
    Ok(sets)
}

/// The order of pieces with these owners and sizes: each is followed by the one
/// that differs in the fewest typical programs. The result depends on nothing
/// else. It only saves space; any order is correct.
fn order(pieces: &BTreeMap<Owners, u64>, typical: &[(u32, Owners)]) -> Vec<Owners> {
    let need = |piece: Owners| typical.iter().map(move |&(w, set)| (w, piece & set != 0));
    let apart = |a: Owners, b: Owners| -> u32 {
        let pairs = need(a).zip(need(b));
        pairs
            .filter(|((_, a), (_, b))| a != b)
            .map(|((w, _), _)| w)
            .sum()
    };
    let users = |a: Owners| -> u32 { need(a).filter(|(_, has)| *has).map(|(w, _)| w).sum() };
    let mut left = pieces.clone();
    let mut order: Vec<Owners> = Vec::new();
    // The most used first. The larger one decides a tie, and then the number.
    while let Some((&next, _)) = left.iter().min_by_key(|&(&piece, &size)| {
        let distance = match order.last() {
            Some(&last) => apart(piece, last),
            None => u32::MAX - users(piece),
        };
        (distance, u64::MAX - size, piece)
    }) {
        left.remove(&next);
        order.push(next);
    }
    order
}

pub(crate) struct Pieces {
    /// The launcher object with a new name for each section of a piece.
    pub(crate) object: Vec<u8>,
    /// Adds the pieces to the linker's own script.
    pub(crate) script: String,
    /// `NAME GROUP` for each function, for `src/native_link_finish.rs`.
    pub(crate) functions: String,
    /// The size of each piece.
    sizes: BTreeMap<String, u64>,
}

pub(crate) fn divide(data: &[u8]) -> Result<Pieces, String> {
    let launcher = Launcher::parse(data)?;
    let owners = launcher.owners()?;
    launcher.check(&owners)?;
    let mut sizes = BTreeMap::new();
    let mut object = data.to_vec();
    let texts = usize::from(launcher.header.e_shstrndx(LE));
    let mut names = launcher.sections[texts]
        .data(LE, data)
        .map_err(|e: object::Error| e.to_string())?
        .to_vec();
    let headers = launcher.header.e_shoff(LE) as usize;
    let place = |index: usize| headers + index * size_of::<SectionHeader64<LE>>();
    for (index, section) in launcher.sections.iter().enumerate() {
        let Some(piece) = launcher.piece(index, owners[index]) else {
            continue;
        };
        let mut section = *section;
        section.sh_name = U32::new(LE, names.len() as u32);
        let start = place(index);
        object[start..start + size_of_val(&section)].copy_from_slice(bytes_of(&section));
        names.extend(piece.bytes().chain([0]));
        let size = sizes.entry(piece).or_insert(0u64);
        *size = size.next_multiple_of(section.sh_addralign(LE).max(1)) + section.sh_size(LE);
    }
    let mut section = launcher.sections[texts];
    section.sh_offset = U64::new(LE, object.len() as u64);
    section.sh_size = U64::new(LE, names.len() as u64);
    let start = place(texts);
    object[start..start + size_of_val(&section)].copy_from_slice(bytes_of(&section));
    object.extend(names);

    let callable = launcher.callable()?;
    let offered = callable.iter().fold(0, |all, (_, group, _)| all | group);
    let typical = typical(offered)?;
    let mut script = String::new();
    for (kind, after) in [("code", ".text"), ("rodata", ".rodata")] {
        script += "SECTIONS\n{\n";
        let prefix = format!("tessera.{kind}.");
        let mut of_kind = BTreeMap::new();
        for (piece, size) in &sizes {
            if let Some(owners) = piece.strip_prefix(&prefix) {
                let owners = Owners::from_str_radix(owners, 16).map_err(|e| e.to_string())?;
                of_kind.insert(owners, *size);
            }
        }
        for owners in order(&of_kind, &typical) {
            let piece = format!("{prefix}{owners:08x}");
            writeln!(script, "  {piece} : {{ *({piece}) }}").unwrap();
        }
        writeln!(script, "}}\nINSERT AFTER {after};").unwrap();
    }
    let mut functions = String::new();
    for (name, group, _) in callable {
        writeln!(functions, "{name} {group:08x}").unwrap();
    }
    Ok(Pieces {
        object,
        script,
        functions,
        sizes,
    })
}

impl Pieces {
    /// Whether the linker made each piece from exactly its own sections.
    pub(crate) fn check(&self, image: &[u8]) -> Result<(), String> {
        let image = Launcher::parse(image)?;
        let mut found = BTreeMap::new();
        for (section, name) in image.sections.iter().zip(&image.names) {
            if name.starts_with(b"tessera.") {
                let name = String::from_utf8_lossy(name).into_owned();
                if found.insert(name.clone(), section.sh_size(LE)).is_some() {
                    return Err(format!("the linker made two sections {name}"));
                }
            }
        }
        if found != self.sizes {
            return Err(format!(
                "the linker placed the pieces of the launcher differently: {found:?}, expected {:?}",
                self.sizes
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::collections::BTreeSet;

    /// The pieces that a function can reach, without the owners.
    pub(crate) fn reached(data: &[u8], function: &str) -> Option<BTreeSet<String>> {
        let launcher = Launcher::parse(data).unwrap();
        let owners = launcher.owners().unwrap();
        let mut waiting = vec![*launcher.defined.get(function)?];
        let mut seen = BTreeSet::new();
        while let Some(at) = waiting.pop() {
            if seen.insert(at) {
                waiting.extend(&launcher.references[at]);
            }
        }
        let pieces = seen.iter().filter_map(|&at| launcher.piece(at, owners[at]));
        Some(pieces.collect())
    }

    /// Pieces that the same programs need are neighbours, whatever their numbers
    /// and sizes are, and every group counts.
    pub(crate) fn typical_programs_decide_the_order() {
        let bit = |name| 1 << GROUPS.iter().position(|(group, _)| *group == name).unwrap();
        let [regex, effects] = DECIDING.map(bit);
        let most = (Owners::MAX >> 1) & !regex;
        let [searching, acting, pure] =
            [most | regex, most, most & !effects].map(|offered| typical(offered).unwrap());
        assert!(searching.iter().all(|(_, set)| set & regex != 0));
        // Such programs have that launcher with and without effects.
        assert!(searching.iter().any(|(_, set)| set & effects != 0));
        assert!(searching.iter().any(|(_, set)| set & effects == 0));
        let decided = |set: Owners| set & (regex | effects);
        assert!(acting.iter().all(|&(_, set)| decided(set) == effects));
        assert!(pure.iter().all(|&(_, set)| decided(set) == 0));
        assert!(!acting.is_empty() && !pure.is_empty());
        let sets = searching.len() + acting.len() + pure.len();
        assert_eq!(sets, TYPICAL.len());
        // A launcher without a group has no set with it.
        let tables = bit("sequences and tables");
        let fewer = typical(most & !effects & !tables).unwrap();
        assert!(!fewer.is_empty() && fewer.iter().all(|(_, set)| set & tables == 0));

        let sets = [(5, 0b001), (3, 0b011), (2, 0b100)];
        let pieces = BTreeMap::from([
            (0b001, 9),
            (0b010, 500),
            (0b011, 7),
            (0b100, 900),
            (0b111, 1),
        ]);
        // All programs need the last piece, 8 of 10 the first and the third.
        assert_eq!(order(&pieces, &sets), [0b111, 0b001, 0b011, 0b010, 0b100]);
        assert!(order(&BTreeMap::new(), &sets).is_empty());
        assert_eq!(order(&pieces, &[]).len(), pieces.len());
    }

    /// The linker follows the script, and making it again gives the same.
    pub(crate) fn pieces_are_in_order(data: &[u8], image: &[u8]) {
        let [first, again] = [divide(data), divide(data)].map(|pieces| pieces.unwrap());
        assert!(first.script == again.script && first.object == again.object);
        let lines = first.script.lines().map(str::trim);
        let listed: Vec<_> = lines
            .filter(|line| line.starts_with("tessera."))
            .map(|line| line.split(' ').next().unwrap())
            .collect();
        let image = Launcher::parse(image).unwrap();
        for kind in ["code", "rodata"] {
            let prefix = format!("tessera.{kind}.");
            let mut placed: Vec<_> = image.sections.iter().zip(&image.names).collect();
            placed.retain(|(_, name)| name.starts_with(prefix.as_bytes()));
            placed.sort_by_key(|(section, _)| section.sh_addr(LE));
            let placed: Vec<_> = placed
                .iter()
                .map(|(_, name)| str::from_utf8(name).unwrap())
                .collect();
            let listed: Vec<_> = listed
                .iter()
                .copied()
                .filter(|name| name.starts_with(&prefix))
                .collect();
            // The numbers of the groups say nothing about who needs a piece.
            assert!(!listed.is_sorted(), "{listed:?}");
            assert!(
                !placed.is_empty() && placed == listed,
                "{placed:?} {listed:?}"
            );
        }
    }

    /// A function without a group, and a linker that places pieces differently.
    pub(crate) fn faults_are_noticed(data: &[u8], image: &[u8]) {
        let change = |data: &[u8], from: &[u8], to: &[u8]| {
            let mut data = data.to_vec();
            let mut at = 0;
            while let Some(next) = data[at..].windows(from.len()).position(|w| w == from) {
                at += next;
                data[at..at + to.len()].copy_from_slice(to);
            }
            assert!(at > 0);
            data
        };
        let error = divide(&change(data, b"nc_utf8_len_v1", b"nc_utf8_new_v1"));
        let error = error.err().unwrap();
        assert!(error.contains("nc_utf8_new_v1 is in no group"), "{error}");
        let pieces = divide(data).unwrap();
        pieces.check(image).unwrap();
        let bad = change(image, b"tessera.code.00000002", b"tessera.code.0000000b");
        let error = pieces.check(&bad).unwrap_err();
        assert!(error.contains("placed the pieces"), "{error}");
    }

    /// Take each owner of a few sections away: the rule notices all of them.
    pub(crate) fn wrong_owners_are_noticed(data: &[u8]) {
        let mut launcher = Launcher::parse(data).unwrap();
        let good = launcher.owners().unwrap();
        launcher.check(&good).unwrap();
        let mut tried = 0;
        for at in (0..good.len()).filter(|&at| good[at] != 0).step_by(37) {
            for bit in 0..GROUPS.len() {
                if good[at] & 1 << bit != 0 {
                    let mut bad = good.clone();
                    bad[at] &= !(1 << bit);
                    let name = String::from_utf8_lossy(launcher.names[at]).into_owned();
                    assert!(launcher.check(&bad).is_err(), "{name} without group {bit}");
                    tried += 1;
                }
            }
        }
        assert!(tried > 100, "{tried}");
        // Nothing may need an unwinding table, whoever has it.
        let table = launcher.names.iter().position(|name| unwinding(name));
        launcher.references[launcher.defined["main"]].push(table.unwrap());
        let error = launcher.check(&vec![EVERYBODY; good.len()]).unwrap_err();
        assert!(error.contains("refers to the unwinding table"), "{error}");
    }
}
