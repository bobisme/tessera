//! `serializeSorted` of composite keys and nested values in packaged native
//! programs, whose text has to equal that of `run` (bn-11b26).
#![cfg(all(
    feature = "native-cranelift",
    target_os = "linux",
    target_env = "gnu",
    target_arch = "x86_64"
))]

#[path = "support/packaged.rs"]
mod packaged;

use packaged::{Packaged, each};

const USE: &str = "use std.collections as c
use std.random as random
use std.seq as seq
s(t) ← c.serializeSorted(t)
";

#[test]
fn sorted_json_of_every_type_follows_run() {
    let packaged = Packaged::new();
    // Name, source, inputs, and part of the text of the first input.
    let cases: &[(&str, &str, &[&str], &str)] = &[
        // Signed Ints, false before true, texts by UTF-8 bytes, and items of a
        // sequence before its length, at each level.
        (
            "keys",
            "main(a, b, d, e, f) : Set (Int, String) × Set (Seq (Seq Int)) × Set (Bool, Bytes) × Set (Seq (Seq String, Rune)) × Set (Seq (Int, Int)) → Seq String ← [s(a), s(b), s(d), s(e), s(f)]\n",
            &[
                r#"[[[1,"b"],[1,"a\u0000"],[1,"a"],[-1,"z"],[1,""],[1,"é"],[1,"z"],[-9223372036854775808,"q"],[9223372036854775807,"a"]],[[[1,2],[3]],[[1,2]],[],[[1],[9]],[[]],[[1,2],[]],[[1,-2],[7]]],[[true,[]],[false,[255]],[false,[1,2]],[false,[1]],[true,[0]]],[[[["b"],"a"]],[[["a","c"],"z"]],[[["a"],"z"],[[],"a"]],[[["a"],"z"]],[[["a"],"é"]],[]],[[[1,2],[3,4]],[[1,2]],[[1,-2],[9,9]],[]]]"#,
                "[[],[],[],[],[]]",
            ],
            r#"[[],[[]],[[1],[9]],[[1,-2],[7]],[[1,2]],[[1,2],[]],[[1,2],[3]]]"#,
        ),
        // Fields are written by name, but ordered as in the type.
        (
            "records",
            "main(a, b) : Set ⟨z: Int ∥ a: String ∥ m: Bool⟩ × Map String ⟨b2: Seq Int ∥ b10: (Int, String) ∥ a: Option (Seq String)⟩ → (String, String) ← (s(a), s(b))\n",
            &[
                r#"[[{"z":2,"a":"q","m":true},{"z":1,"a":"r","m":false},{"z":1,"a":"r","m":true},{"z":1,"a":"","m":true}],[["y",{"b2":[1,2],"b10":[3,"\"\\\n\u0001\u007f"],"a":null}],["x",{"b2":[],"b10":[-3,"🦀"],"a":{"some":["p",""]}}]]]"#,
            ],
            r#"[["x",{"a":{"some":["p",""]},"b10":[-3,"🦀"],"b2":[]}]"#,
        ),
        (
            "leaves",
            "main(m, b) : Map Int (F64, F32, Rune, Bytes, Timestamp, Duration, Bool) × Map (Seq Bool) (Seq Bool) → (String, String, String) ← (s(m), s(b), s(c.mapFromEntries(map(e ↦ (e.0, ()), c.mapEntries(m)))))\n",
            &[
                r#"[[[4,[0.1,0.1,"\"",[0,255],5,-7,true]],[-1,[-0.0,-0.0,"é",[],-9223372036854775808,0,false]],[2,[1e300,1e-40,"\n",[7],0,9,true]],[3,[5e-324,16777216.0,"a",[1],1,1,true]],[1,[123456789.125,3,"b",[1,1],1,1,true]]],[[[true,false],[]],[[true],[false,true]],[[],[true]]]]"#,
            ],
            r#"[-1,[0.0,0.0,"é",[],-9223372036854775808,0,false]]"#,
        ),
        // The tables inside are sorted as well, also after updates, which give
        // large ones an allocation of their own.
        (
            "tables",
            "main(m, xs) : Map (Int, String) (Seq String) × Seq ((Int, String), Seq String) → Seq String ←
  grown ← fold((t, x) ↦ c.mapInsert(x.0, seq.append(if c.containsKey(x.0, t) then c.mapGet(x.0, t) else [], x.1), t), m, seq.append(seq.append(xs, xs), xs))
  nested ← c.mapFromEntries([(2, (grown, c.setFromItems(map(x ↦ x.0, xs)))), (1, (m, c.setFromItems(map(x ↦ x.0, c.mapEntries(m)))))])
  small ← c.mapFromEntries(map(x ↦ (x.0.1, c.mapFromEntries(map(y ↦ (y, x.0.0), x.1))), xs))
  again ← fold((t, x) ↦ c.mapInsert(length(t) - 3, c.mapInsert(x.0, x.1, grown), t), c.mapFromEntries([(0, grown)]), xs)
  [s(m), s(grown), s(nested), s(small), s(again), s(c.mapRemove((1, \"b\"), grown)), s(c.multimapFromEntries(xs)), s(c.frequencies(map(x ↦ x.1, xs)))]
",
            &[
                r#"[[[[1,"b"],["x","a text on the heap, longer than a word"]],[[1,"a"],[]],[[-5,"b"],["q"]]],[[[1,"b"],["y","another text on the heap, longer than a word"]],[[7,""],["b","a","é"]],[[1,"a"],["z"]],[[7,""],["b"]]]]"#,
                "[[],[]]",
                r#"[[],[[[3,"c"],["z","y","x"]],[[2,"c"],[]]]]"#,
            ],
            r#"[[-5,"b"],["q"]],[[1,"a"],[]],[[1,"b"],["#,
        ),
        // What follows an absent value, or a record whose last field by name is
        // not the last of its type.
        (
            "after",
            "main(m) : Map Int (Option (Int, String), ⟨z: Int ∥ a: Option Int⟩, Option Int, String) → String ← s(m)\n",
            &[
                r#"[[[2,[null,{"z":5,"a":{"some":6}},null,"last"]],[1,[{"some":[7,"x"]},{"z":8,"a":null},{"some":9},"end"]]]]"#,
            ],
            r#"[2,[null,{"a":{"some":6},"z":5},null,"last"]]"#,
        ),
        // Without effects no value holds an I/O error.
        (
            "io-error",
            "absent(n) : Int → Option IOError ← None()\nmain(xs) : Seq Int → String ← s(c.mapFromEntries(map(x ↦ (x, (absent(x), x)), xs)))\n",
            &["[[2,1]]"],
            "[[1,[null,1]],[2,[null,2]]]",
        ),
        // Only this error has no name around it.
        (
            "results",
            "pick(n) : Int → Result (Int, String) (Seq Int) ← if n > 1 then Ok((n, \"x\")) else Err([n, n])
main(xs, bs) : Seq Int × Seq Bytes → (String, String, String) ← (s(c.mapFromEntries(map(x ↦ (x, pick(x)), xs))), s(c.mapFromEntries(map(b ↦ (b, decodeUtf8(b)), bs))), s(c.mapFromEntries(map(b ↦ (b, (1, decodeUtf8(b), \"last\")), bs))))\n",
            &["[[3,1,2],[[97],[97,255],[]]]"],
            r#"[[97,255],{"byteOffset":1}]"#,
        ),
        // An array writes its shape, and a sequence made from it does not.
        (
            "arrays",
            "plain(v) : Seq Int → Seq Int ← v
main(v, a, f) : Vec Int k × Matrix Bool m n × Matrix F64 p q → Seq String ←
  [s(c.mapFromEntries([(1, v)])), s(c.mapFromEntries([(1, plain(v))])), s(c.mapFromEntries([(1, (v > 1, [v, v * 2], Some(v)))])), s(c.mapFromEntries([(\"b\", a), (\"a\", a)])), s(c.mapFromEntries([(1, ⟨z: f ∥ row: f[0]⟩)]))]\n",
            &["[[3,1,2],[[true,false],[false,false],[true,true]],[[1.5,-0.0]]]"],
            r#"[[1,{"cells":[3,1,2],"shape":[3]}]]"#,
        ),
        (
            "random-key",
            "main(k, t) : RandomKey × String → String ← s(c.mapFromEntries([(1, random.derive(random.derive(k, -7), t))]))\n",
            &[r#"[{"generator":"philox4x32-10/1","seed":18446744073709551615,"path":[]},"é\"\n"]"#],
            r#""path":[{"int":-7},{"text":"é"#,
        ),
        (
            "many",
            "main(n) : Int → (String, Int) ←
  t ← c.mapFromEntries(map(i ↦ ((i × 7919 - 100 × quotient(i × 7919, 100), f\"key {n - i}\"), [i]), range(0, n)))
  (s(c.mapFromEntries(seq.take(3, c.mapEntries(t)))), length(s(t)))\n",
            &["[5000]", "[1]"],
            "[0,",
        ),
    ];
    each(cases, |&(name, source, inputs, part)| {
        let source = source.replace("range(", "seq.range(");
        let program = packaged.program(name, &format!("{USE}{source}"));
        let program = packaged::Program {
            // Stock Rust does not have `serializeSorted`.
            stock: false,
            ..program
        };
        let cases: Vec<_> = inputs.iter().map(|input| ("", *input)).collect();
        let runs = packaged.compare(&program, &cases);
        assert!(
            runs.iter().all(|run| run.status.success()),
            "{name}: {runs:?}"
        );
        // The text is a string inside the JSON of the run.
        let quoted = serde_json::to_string(part).unwrap();
        let first = String::from_utf8_lossy(&runs[0].stdout).into_owned();
        assert!(
            first.contains(quoted.trim_matches('"'))
                || first.contains(&quoted[1..quoted.len() - 1]),
            "{name}: {first}"
        );
    });
}

/// The language refuses variants, also in a native build, so the runtime never
/// meets a recursive value here.
#[test]
fn recursive_values_and_keys_are_refused_by_type() {
    let packaged = Packaged::new();
    for (name, source, message) in [
        (
            "boxed",
            "type Tree ← Leaf | Node(Tree, Int, Tree)\nmain(n) : Int → String ← s(c.mapFromEntries([(n, Node(Leaf(), n, Leaf()))]))\n",
            "serializeSorted does not accept Map Int Tree",
        ),
        (
            "recursive-key",
            "type Tree ← Leaf | Many(Seq Tree)\nmain(n) : Int → String ← s(c.setFromItems([Many([Leaf()])]))\n",
            "serializeSorted does not accept Set Tree",
        ),
    ] {
        let program = packaged.program(name, &format!("{USE}{source}"));
        let (built, binary) = packaged.build(&program, "cranelift");
        let error = String::from_utf8_lossy(&built.stderr);
        assert!(!built.status.success() && !binary.exists(), "{name}");
        assert!(error.contains(message), "{name}: {error}");
    }
}
