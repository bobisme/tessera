//! `sha256Hex` in packaged native programs and in programs built with Rust
//! (bn-285ug).
#![cfg(all(
    feature = "native-cranelift",
    target_os = "linux",
    target_env = "gnu",
    target_arch = "x86_64"
))]

#[path = "support/packaged.rs"]
mod packaged;

use packaged::Packaged;

/// A text repeated, and its digest.
fn check(packaged: &Packaged, name: &str, vectors: &[(&str, usize, &str)]) {
    let source =
        "main(xs, s) : Seq String × String → Seq String ← map(x ↦ sha256Hex(encodeUtf8(x)), xs)\n";
    let texts: Vec<_> = vectors.iter().map(|v| v.0.repeat(v.1)).collect();
    let input = serde_json::to_string(&(texts, "")).unwrap();
    let runs = packaged.compare(&packaged.program(name, source), &[("", &input)]);
    let expected: Vec<_> = vectors.iter().map(|v| v.2).collect();
    assert_eq!(
        String::from_utf8_lossy(&runs[0].stdout).trim(),
        format!("⟨result: {expected:?}⟩")
    );
}

/// The examples that NIST publishes for FIPS 180-4.
#[test]
fn published_vectors_match() {
    let vectors = [
        (
            "",
            1,
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
        ),
        (
            "abc",
            1,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
        ),
        (
            "abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq",
            1,
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1",
        ),
        (
            "abcdefghbcdefghicdefghijdefghijkefghijklfghijklmghijklmnhijklmnoijklmnopjklmnopqklmnopqrlmnopqrsmnopqrstnopqrstu",
            1,
            "cf5b16a778af8380036ce59e7b0492370b249b11e8f07a51afac45037afee9d1",
        ),
        (
            "a",
            1_000_000,
            "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0",
        ),
    ];
    check(&Packaged::new(), "published", &vectors);
}

/// The padding fits in the last block up to 55 bytes, and the block is full at
/// 64. The digests come from OpenSSL.
#[test]
fn lengths_around_a_block_match() {
    let packaged = Packaged::new();
    let digests = [
        (
            55,
            "9f4390f8d30c2dd92ec9f095b65e2b9ae9b0a925a5258e241c9f1e910f734318",
        ),
        (
            56,
            "b35439a4ac6f0948b6d6f9e3c6af0f5f590ce20f1bde7090ef7970686ec6738a",
        ),
        (
            63,
            "7d3e74a05d7db15bce4ad9ec0658ea98e3f06eeecf16b4c6fff2da457ddc2f34",
        ),
        (
            64,
            "ffe054fe7ae0cb6dc65c3af9b61d5209f439851db43d0ba5997337df154668eb",
        ),
        (
            65,
            "635361c48bb9eab14198e76ea8ab7f1a41685d6ad62aa9146d301d4f17eb0ae0",
        ),
    ];
    let vectors = digests.map(|(length, digest)| ("a", length, digest));
    check(&packaged, "lengths", &vectors);
    // Each length up to three blocks, and bytes that are not UTF-8.
    let source = "main(raws, s) : Seq Bytes × String → (Seq String, String) ← (map(raw ↦ sha256Hex(raw), raws), s)\n";
    let raws: Vec<Vec<u8>> = (0..=192u8)
        .map(|length| {
            (0..length)
                .map(|at| at.wrapping_mul(151) ^ length)
                .collect()
        })
        .collect();
    let input = serde_json::to_string(&(raws, "")).unwrap();
    let runs = packaged.compare(&packaged.program("raw", source), &[("", &input)]);
    assert!(runs[0].status.success(), "{runs:?}");
}

/// Each digest replaces the text that it was made of, and is kept after it.
/// The harness overwrites freed memory.
#[test]
fn digests_outlive_their_input() {
    let packaged = Packaged::new();
    let source = "use std.seq (append)
type Kept ← ⟨last: String ∥ all: Seq String⟩
step(kept, text) : Kept × String → Kept ←
  digest ← sha256Hex(encodeUtf8(f\"{kept.last}{text}\"))
  ⟨last: digest ∥ all: append(kept.all, [digest])⟩
chain(n, text) : Int × String → String ← iterate(t ↦ sha256Hex(encodeUtf8(t)), n, text)
main(texts, n, s) : Seq String × Int × String → (Kept, String, Bool) ←
  (fold(step, ⟨last: s ∥ all: []⟩, texts), chain(n, s), sha256Hex(encodeUtf8(s)) = chain(1, s))
";
    let program = packaged.program("outlive", source);
    let inputs = [
        r#"[["a","","é"],3,"start"]"#,
        r#"[[],0,""]"#,
        r#"[["x"],1000,"start"]"#,
    ];
    let runs = packaged.compare(&program, &inputs.map(|input| ("", input)));
    assert!(runs.iter().all(|run| run.status.success()), "{runs:?}");
    // A digest fixes no extent, so it can stand between arrays that share one.
    let source = "main(a, raw, b) : Vec Int n × Bytes × Vec Int n → (Vec Int n, String) ←
  digest ← sha256Hex(raw)
  (if digest < \"8\" then a else b, digest)
";
    let program = packaged.program("extents", source);
    let inputs = [
        "[[1,2],[],[3,4]]",
        "[[1,2],[97],[3,4]]",
        "[[1],[],[3,4]]",
        "[[1],[256],[3]]",
    ];
    let runs = packaged.compare(&program, &inputs.map(|input| ("", input)));
    let succeeded = runs.iter().filter(|run| run.status.success()).count();
    assert_eq!(succeeded, 2, "{runs:?}");
}

/// What is left before `examples/shakespeare.tes` builds. Lift it with the
/// second part of bn-285ug.
#[test]
fn random_keys_are_refused() {
    let packaged = Packaged::new();
    let source = "use std.random (Key, derive, uniformInt)
main(root, label) : Key × String → (Int, String) ← (uniformInt(derive(root, label), 0, 100), label)
";
    let input = r#"[{"generator":"philox4x32-10/1","seed":7,"path":[]},"a"]"#;
    packaged.refuses(
        &packaged.program("key", source),
        ("", input),
        ("entry", "native SSA input type RandomKey"),
    );
}
