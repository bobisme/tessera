//! Distribution-time build shared by the package builder and launcher tests.
use std::{
    env,
    path::{Path, PathBuf},
    process::Command,
};

pub(crate) const TARGET: &str = "x86_64-unknown-linux-gnu";
pub(crate) const CARGO_ARGS: &[&str] =
    &["rustc", "--release", "--locked", "--target", TARGET, "-j4"];
pub(crate) const FLAGS: &[&str] = &["-Crelocation-model=pic", "-Ctarget-cpu=x86-64"];
/// With several units, new code moves other functions between them, which inlines
/// those differently and changes programs that do not use it: two empty helpers
/// made them 435 bytes larger (bn-10zoj). This includes the crates that a launcher
/// uses, and makes programs smaller.
const ONE_UNIT: &[&str] = &["--config", "profile.release.codegen-units=1"];
/// For the launchers of a test. The runtime must do the same however it is
/// compiled, and this much inlining shows LLVM most of what the code does. That
/// is how bn-3dwaa was found (`tests/native_recompiled.py`).
#[allow(dead_code)]
pub(crate) const INLINED: &[&str] = &["-Cllvm-args=-inline-threshold=2000"];
pub(crate) const ROOTS: &[&str] = &[
    "-Wl,--gc-sections,-u,main,-u,tessera_no_backtrace_v1",
    "-Wl,-u,tessera_launcher_form_scalar_v1,-u,tessera_launcher_form_arrays_v1,-u,tessera_launcher_form_flat_v1",
    "-Wl,-u,nc_utf8_len_v1,-u,nc_utf8_slice_v1,-u,nc_utf8_split_count_v1,-u,nc_utf8_copy_v1,-u,nc_utf8_release_v1,-u,nc_utf8_extend_v1",
    "-Wl,-u,nc_unicode_lower_v1,-u,nc_unicode_upper_v1,-u,nc_unicode_is_letter_v1,-u,nc_unicode_is_upper_v1,-u,nc_unicode_is_lower_v1,-u,nc_unicode_is_space_v1,-u,nc_unicode_normalize_v1",
    "-Wl,-u,nc_unicode_grapheme_offsets_v1,-u,nc_unicode_graphemes_v1",
    "-Wl,-u,nc_snapshot_i64_v1,-u,nc_snapshot_bool_v1,-u,nc_snapshot_f32_v1,-u,nc_snapshot_f64_v1",
    "-Wl,-u,nc_seq_i64_alloc_v1,-u,nc_seq_i64_copy_v1,-u,nc_seq_i64_release_v1,-u,nc_table_i64_pair_v1",
    "-Wl,-u,nc_utf8_compare_v1,-u,nc_rows_alloc_v1,-u,nc_rows_copy_v1,-u,nc_rows_release_v1,-u,nc_rows_text_v1,-u,nc_rows_word_v1",
    "-Wl,-u,nc_rows_set_text_v1,-u,nc_rows_grow_v1,-u,nc_rows_set_word_v1,-u,nc_rows_table_v1,-u,nc_rows_change_v1,-u,nc_rows_find_v1,-u,nc_rows_equal_v1",
    "-Wl,-u,nc_rows_frequencies_v1,-u,nc_rows_rune_frequencies_v1,-u,nc_rows_runes_v1,-u,nc_rows_words_v1,-u,nc_rows_slice_v1",
    "-Wl,-u,nc_rows_set_f64_v1,-u,nc_seq_i64_extend_v1",
    "-Wl,-u,nc_rows_order_v1,-u,nc_rows_order_span_v1,-u,nc_rows_pick_v1,-u,nc_rows_reorder_v1,-u,nc_rows_pick_span_v1,-u,nc_rows_sort_v1,-u,nc_rows_sort_span_v1",
    "-Wl,-u,nc_rows_span_v1,-u,nc_rows_f32_v1,-u,nc_rows_f64_v1,-u,nc_rows_set_span_v1,-u,nc_rows_set_f32_v1",
    "-Wl,-u,nc_rows_remove_v1,-u,nc_rows_flatten_v1,-u,nc_rows_flatten_span_v1,-u,nc_rows_group_v1,-u,nc_rows_group_i64_v1",
    "-Wl,-u,nc_rows_match_v1,-u,nc_rows_match_left_i64_v1,-u,nc_rows_match_right_i64_v1,-u,nc_rows_match_i64_v1",
    "-Wl,-u,nc_rows_same_deep_v1,-u,nc_rows_equal_deep_v1,-u,nc_rows_seek_key_v1,-u,nc_rows_find_key_v1,-u,nc_rows_place_key_v1,-u,nc_rows_remove_key_v1,-u,nc_rows_index_v1,-u,nc_rows_index_span_v1",
    "-Wl,-u,nc_rows_count_v1,-u,nc_rows_count_span_v1,-u,nc_rows_distinct_v1,-u,nc_rows_distinct_span_v1,-u,nc_rows_items_v1",
    "-Wl,-u,nc_rows_make_v1,-u,nc_rows_child_v1,-u,nc_rows_set_child_v1,-u,nc_rows_extend_v1,-u,nc_rows_place_v1,-u,nc_rows_swap_v1,-u,nc_rows_swap_span_v1,-u,nc_rows_bytes_v1,-u,nc_rows_set_bytes_v1",
    "-Wl,-u,nc_rows_filter_v1,-u,nc_rows_sorted_v1,-u,nc_rows_from_i64_v1,-u,nc_rows_to_i64_v1,-u,nc_rows_frequencies_i64_v1",
    "-Wl,-u,nc_cells_f64_v1,-u,nc_cells_release_f64_v1,-u,nc_rows_to_f64_v1,-u,nc_rows_from_f64_v1",
    "-Wl,-u,nc_cells_f32_v1,-u,nc_cells_release_f32_v1,-u,nc_rows_to_f32_v1,-u,nc_rows_from_f32_v1",
    "-Wl,-u,nc_array_product_i64_v1,-u,nc_array_product_f64_v1,-u,nc_array_product_f32_v1",
    "-Wl,-u,nc_utf8_trim_v1,-u,nc_utf8_to_f64_v1,-u,nc_utf8_offsets_v1,-u,nc_rows_split_v1,-u,nc_rows_concat_v1,-u,nc_rows_format_i64_v1",
    "-Wl,-u,nc_rows_format_bool_v1,-u,nc_rows_format_rune_v1,-u,nc_rows_format_f32_v1,-u,nc_rows_format_f64_v1,-u,nc_rows_same_v1,-u,nc_seq_i64_same_v1",
    "-Wl,-u,nc_bytes_copy_v1,-u,nc_bytes_release_v1,-u,nc_bytes_same_v1,-u,nc_bytes_encode_v1,-u,nc_bytes_decode_v1",
    "-Wl,-u,nc_bytes_decode_chunk_v1,-u,nc_bytes_get_v1,-u,nc_bytes_slice_v1,-u,nc_bytes_rune_v1,-u,nc_bytes_extend_v1",
    "-Wl,-u,nc_rows_join_v1,-u,nc_rows_replace_v1,-u,nc_rows_set_replaced_v1,-u,nc_rows_join_bytes_v1,-u,nc_rows_to_bytes_v1,-u,nc_rows_from_bytes_v1,-u,nc_rows_from_runes_v1,-u,nc_json_look_v1,-u,nc_json_token_v1,-u,nc_json_quote_v1,-u,nc_bytes_decode_lossy_v1,-u,nc_bytes_find_v1",
    "-Wl,-u,nc_bytes_sha256_v1",
    "-Wl,-u,nc_f64_acos_v1,-u,nc_f64_asin_v1,-u,nc_f64_atan_v1,-u,nc_f64_atan2_v1,-u,nc_f64_cos_v1,-u,nc_f64_exp_v1,-u,nc_f64_ln_v1",
    "-Wl,-u,nc_f64_log10_v1,-u,nc_f64_log2_v1,-u,nc_f64_power_v1,-u,nc_f64_remainder_v1,-u,nc_f64_sin_v1,-u,nc_f64_tan_v1,-u,nc_f64_tanh_v1",
    "-Wl,-u,nc_recursion_ready_v1,-u,nc_recursion_room_v1,-u,nc_recursion_enter_v1",
    "-Wl,-u,nc_timestamp_text_v1",
    "-Wl,-u,nc_random_derive_int_v1",
    "-Wl,-u,nc_random_derive_text_v1",
    "-Wl,-u,nc_random_int_v1",
    "-Wl,-u,nc_random_key_v1,-u,nc_random_split_v1,-u,nc_random_unit_v1",
    "-Wl,-u,nc_random_save_v1,-u,nc_random_restore_v1",
    "-Wl,-u,nc_rows_show_v1",
    "-Wl,-u,nc_rows_json_v1",
    "-Wl,-u,nc_schema_read_v1,-u,nc_schema_print_v1",
];
/// Of the launchers for programs without effects.
pub(crate) const PLAIN_ROOTS: &[&str] = &["-Wl,-u,tessera_launcher_form_bench_v1"];
pub(crate) const PROVIDER_ROOTS: &[&str] = &[
    "-Wl,-u,nc_effect_text_v1,-u,nc_effect_control_v1,-u,nc_effect_text_word_v1,-u,nc_effect_text_bytes_v1",
    "-Wl,-u,nc_effect_bytes_v1,-u,nc_effect_args_v1,-u,nc_effect_chunks_v1,-u,nc_effect_counts_v1,-u,nc_effect_own_text_v1,-u,nc_effect_decode_v1,-u,nc_effect_error_text_v1,-u,nc_effect_show_v1",
    "-Wl,-u,tessera_launcher_form_flat_stop_v1",
    "-Wl,-u,nc_task_give_v1,-u,nc_task_take_v1,-u,nc_task_rights_v1,-u,nc_task_outcome_v1",
    "-Wl,-u,nc_task_serve_v1,-u,nc_task_request_stop_v1",
    "-Wl,-u,nc_stdin_text_v1,-u,nc_stdin_bytes_v1",
    "-Wl,-u,nc_env_get_v1",
    "-Wl,-u,nc_fs_write_text_v1,-u,nc_fs_rename_v1",
    "-Wl,-u,nc_random_system_v1,-u,nc_random_refused_v1",
    "-Wl,-u,nc_path_join_v1,-u,nc_path_display_v1",
];
pub(crate) const NETWORK_ROOTS: &[&str] = &[
    "-Wl,-u,nc_net_read_v1,-u,nc_net_write_v1,-u,nc_http_receive_v1,-u,nc_http_respond_v1,-u,nc_net_resolve_v1,-u,nc_http_get_v1",
];

pub(crate) const REGEX_ROOTS: &[&str] = &["-Wl,-u,nc_regex_spans_v1"];

/// A variant of the launcher. A package has an object and an image of each, and
/// `tessera` contains the images.
pub(crate) struct Launcher {
    pub(crate) component: &'static str,
    pub(crate) object: &'static str,
    pub(crate) image: &'static str,
    /// The part of the build directory that is its own.
    pub(crate) directory: &'static str,
    pub(crate) feature: Option<&'static str>,
    pub(crate) roots: &'static [&'static [&'static str]],
    /// Functions of the program that it calls.
    pub(crate) openings: &'static [&'static str],
    /// Constants of the program that it reads, beside those that every launcher does.
    pub(crate) constants: &'static [&'static str],
}

/// A new variant needs only an entry here.
pub(crate) const LAUNCHERS: &[Launcher] = &[
    Launcher {
        component: "native-launcher-v1",
        object: "launcher-v1.o",
        image: "launcher-v1.image",
        directory: "plain",
        feature: None,
        roots: &[PLAIN_ROOTS],
        openings: &["tessera_launcher_entry_v1"],
        constants: &[],
    },
    Launcher {
        component: "native-provider-v1",
        object: "provider-launcher-v1.o",
        image: "provider-launcher-v1.image",
        directory: "provider",
        feature: Some("ordered-provider"),
        roots: &[PROVIDER_ROOTS],
        openings: &["tessera_launcher_entry_v1", "tessera_task_entry_v1"],
        constants: &[],
    },
    Launcher {
        component: "native-network-v1",
        object: "network-launcher-v1.o",
        image: "network-launcher-v1.image",
        directory: "network",
        feature: Some("ordered-network"),
        roots: &[PROVIDER_ROOTS, NETWORK_ROOTS],
        openings: &["tessera_launcher_entry_v1", "tessera_task_entry_v1"],
        constants: &[],
    },
    // The plain launcher and the evaluator of `tessera run`. It is no part of the
    // others, so that they are the same whether this one exists or not.
    Launcher {
        component: "native-second-run-v1",
        object: "second-run-launcher-v1.o",
        image: "second-run-launcher-v1.image",
        directory: "second-run",
        feature: Some("second-run"),
        roots: &[PLAIN_ROOTS],
        openings: &["tessera_launcher_entry_v1"],
        constants: &["tessera_second_run_v1"],
    },
    // Everything, so that one image is enough for programs with regular
    // expressions, whatever else they use.
    Launcher {
        component: "native-regex-v1",
        object: "regex-launcher-v1.o",
        image: "regex-launcher-v1.image",
        directory: "regex",
        feature: Some("regex"),
        roots: &[PLAIN_ROOTS, PROVIDER_ROOTS, NETWORK_ROOTS, REGEX_ROOTS],
        openings: &["tessera_launcher_entry_v1", "tessera_task_entry_v1"],
        constants: &[],
    },
];

/// With the value 1, debug builds and the packages of tests have the evaluator too.
pub(crate) const SECOND_RUN: &str = "TESSERA_SECOND_RUN";

/// The launchers to build. The evaluator is made of all of `src`, so its launcher would
/// be made again after each change there, which takes minutes. A `quick` build leaves it
/// out, and `tessera` then says so where a program needs it.
pub(crate) fn launchers(quick: bool) -> impl Iterator<Item = &'static Launcher> + Clone {
    let all = !quick || env::var_os(SECOND_RUN).is_some_and(|value| value == "1");
    LAUNCHERS
        .iter()
        .filter(move |it| all || it.feature != Some("second-run"))
}

pub(crate) fn cargo() -> std::ffi::OsString {
    env::var_os("CARGO").unwrap_or_else(|| "cargo".into())
}

/// Launcher builds that test processes share.
#[allow(dead_code)]
pub(crate) fn shared() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("target/test-launcher")
}

/// The command that builds one variant of the launcher, and what it writes.
/// `more` are flags for a test.
pub(crate) fn archive(
    source: &Path,
    target_dir: &Path,
    feature: Option<&str>,
    more: &[&str],
) -> (Command, PathBuf) {
    let mut command = Command::new(cargo());
    command
        .args(CARGO_ARGS)
        .arg("--manifest-path")
        .arg(source.join("Cargo.toml"))
        .arg("--target-dir")
        .arg(target_dir);
    if let Some(feature) = feature {
        command.args(["--features", feature]);
    }
    command.args(ONE_UNIT);
    command
        .arg("--")
        .args(FLAGS)
        .args(more)
        // A distribution build must not borrow an enclosing invocation's
        // flags or wrappers for its independently identified launcher.
        .env_remove("CARGO_ENCODED_RUSTFLAGS")
        .env_remove("RUSTFLAGS")
        .env_remove("RUSTC_WRAPPER")
        .env_remove("RUSTC_WORKSPACE_WRAPPER");
    if let Some(rustc) = env::var_os("RUSTC") {
        command.env("RUSTC", rustc);
    }
    let archive = target_dir
        .join(TARGET)
        .join("release/libtessera_native_launcher.a");
    (command, archive)
}
