//! Edition-scoped primitive descriptions. Target eligibility is a necessary
//! condition; the selected backend still validates shapes and the whole graph.
use crate::{Graph, Op, modules::EDITION};
use serde::Serialize;
use serde_json::{Value, json};

#[derive(Serialize)]
pub struct Primitive {
    pub name: &'static str,
    pub arguments: &'static [&'static str],
    pub arity: usize,
    pub glyphs: &'static [&'static str],
    pub signature: &'static str,
    pub shape: &'static str,
    pub ties: &'static str,
    pub empty: &'static str,
    pub effects: &'static [&'static str],
    pub failures: &'static [&'static str],
    pub laws: &'static [&'static str],
    pub targets: &'static [&'static str],
    pub simulation: &'static str,
    #[serde(skip)]
    lower: Option<fn() -> Op>,
}

impl Primitive {
    pub fn describe(&self) -> String {
        let text = format!(
            "{} : {}\nArguments: {}\nShape: {}. Empty: {}. Ties: {}.\nChecked failures: {}. Targets: {}.\n{}",
            self.name,
            self.signature,
            self.arguments.join(", "),
            self.shape,
            self.empty,
            self.ties,
            if self.failures.is_empty() {
                "none".into()
            } else {
                self.failures.join(", ")
            },
            self.targets.join(", "),
            self.laws.join(" ")
        );
        if self.effects.is_empty() {
            text
        } else {
            format!(
                "{text}\nEffects: {}. Simulation: {}.",
                self.effects.join(", "),
                self.simulation
            )
        }
    }
}

const CPU: &[&str] = &["cpu"];
const CPU_AND_INTERPRETER: &[&str] = &["cpu", "interpreter"];
const MAP: &[&str] = &["cpu", "cuda", "cuda-tree"];
const MATRIX: &[&str] = &["cpu", "cuda", "cuda-tree", "cublas"];
const TREE: &[&str] = &["cpu", "cuda-tree"];
const NA: &str = "not applicable";
const FIRST: &str = "first occurrence";
const ORDER: &str = "preserve input order";

macro_rules! entry {
    ($name:literal, [$($arg:literal),*], $glyphs:expr, $ty:literal, $shape:literal,
     $ties:expr, $empty:literal, $fail:expr, $law:literal, $targets:expr, $lower:expr) => {
        Primitive {
            name: $name, arguments: &[$($arg),*], arity: (&[$($arg),*] as &[&str]).len(),
            glyphs: $glyphs, signature: $ty, shape: $shape, ties: $ties,
            empty: $empty, effects: &[], failures: $fail, laws: &[$law],
            targets: $targets, simulation: "pure", lower: $lower,
        }
    }
}

macro_rules! scoped_entry {
    ($name:literal, [$($arg:literal),*], $ty:literal, $fail:expr, $law:literal, $effects:expr, $simulation:literal) => {
        Primitive {
            effects: $effects,
            simulation: $simulation,
            ..entry!($name, [$($arg),*], &[], $ty, "scalar", NA, "not applicable", $fail, $law, &["interpreter"], None)
        }
    }
}

macro_rules! native_scoped_entry {
    ($($args:tt)*) => {
        Primitive {
            targets: CPU_AND_INTERPRETER,
            ..scoped_entry!($($args)*)
        }
    }
}

// Separate entries for overloads with different arities or execution targets.
// The bracketed index expression of einsum is static syntax, not an operand.
#[rustfmt::skip]
pub static PRIMITIVES: &[Primitive] = &[
    scoped_entry!("withFile", ["path", "mode", "callback"], "(String or Path, ReadOnly, scoped File ↦ Result T IOError) → Result T IOError", &[], "Acquire one cursor and lend it only during the callback.", &["fs.read"], "requires a scoped filesystem provider"),
    scoped_entry!("readUpTo", ["count", "file"], "(Int, scoped File) → Result Bytes IOError", &["precondition"], "Read at most count bytes, advancing the cursor by the bytes returned.", &["fs.read"], "requires a scoped filesystem provider"),
    scoped_entry!("streamFile", ["count", "path"], "(Int, String or Path) → Stream Bytes IOError", &["precondition"], "Require a positive chunk size. Open on the first pull and close at end, on failure, or at the collection bound.", &[], "pulls require a scoped filesystem provider"),
    entry!("origin.withRows", ["rows", "callback"], &[], "(Seq A, scoped Rows A ↦ T) → T", "scalar", NA, "not applicable", &[], "Introduce a fresh origin that cannot leave the callback.", CPU_AND_INTERPRETER, None),
    entry!("origin.project", ["callback", "rows"], &[], "(A ↦ B, Rows A) → Rows B", "scalar", NA, "not applicable", &[], "Keep the source origin and row order.", CPU_AND_INTERPRETER, None),
    entry!("origin.mask", ["callback", "rows"], &[], "(A ↦ Bool, Rows A) → Mask", "scalar", NA, "not applicable", &[], "Produce one Boolean per row with the same origin.", CPU_AND_INTERPRETER, None),
    entry!("origin.select", ["mask", "rows", "callback"], &[], "(Mask, Rows A, scoped Rows A ↦ T) → T", "scalar", NA, "not applicable", &["precondition"], "Require one origin for mask and rows. The selection has a fresh origin.", CPU_AND_INTERPRETER, None),
    entry!("origin.join", ["left", "right", "callback"], &[], "(Rows (K, A), Rows (K, B), scoped Rows (K, A, B) ↦ T) → T", "scalar", NA, "not applicable", &["resource_limit"], "Inner join with all duplicates in left-then-right order; introduce a fresh origin.", CPU_AND_INTERPRETER, None),
    entry!("origin.leftJoin", ["left", "right", "callback"], &[], "(Rows (K, A), Rows (K, B), scoped Rows (K, A, Option B) ↦ T) → T", "scalar", NA, "not applicable", &["resource_limit"], "Left join with all duplicates in left-then-right order; introduce a fresh origin.", CPU_AND_INTERPRETER, None),
    entry!("origin.zipAligned", ["left", "right"], &[], "(Rows A, Rows B) → Seq (A, B)", "scalar", NA, "not applicable", &["precondition"], "Require one origin and pair rows in order.", CPU_AND_INTERPRETER, None),
    entry!("origin.values", ["rows"], &[], "Rows A → Seq A", "scalar", NA, "not applicable", &[], "Forget the row origin.", CPU_AND_INTERPRETER, None),
    scoped_entry!("origin.withParameters", ["parameters", "callback"], "(Seq P, scoped Parameters P ↦ T) → T", &[], "Introduce a fresh parameter origin for the callback.", &[], "ordered interpreter"),
    scoped_entry!("origin.state", ["callback", "parameters"], "(P ↦ S, Parameters P) → State S", &[], "Initialize one state value per parameter under the same origin.", &[], "ordered interpreter"),
    scoped_entry!("origin.pairState", ["state", "parameters"], "(State S, Parameters P) → Seq (P, S)", &["precondition"], "Require one origin for state and parameters.", &[], "ordered interpreter"),
    scoped_entry!("origin.restoreTenant", ["id", "callback"], "(String, scoped Tenant ↦ T) → Result T IOError", &[], "Check all grant layers and validate a stored ID before opening a fresh tenant scope.", &["tenant.restore"], "requires a trusted tenant registry"),
    scoped_entry!("origin.tenantId", ["tenant"], "Tenant → String", &[], "Return a storable identifier without authority.", &[], "ordered interpreter"),
    entry!("true", [], &[], "() → Bool", "scalar", NA, "no inputs", &[], "Boolean true.", CPU, None),
    entry!("false", [], &[], "() → Bool", "scalar", NA, "no inputs", &[], "Boolean false.", CPU, None),
    entry!("not", ["value"], &[], "Bool → Bool", "scalar", NA, "requires an argument", &[], "Boolean negation; no truthiness.", CPU, None),
    entry!("negate", ["value"], &["-","−"], "numeric → numeric", "scalar", NA, "requires an argument", &["arithmetic","resource_limit"], "The smallest I64 overflows.", CPU, None),
    entry!("equality", ["left","right"], &["=","==","≠","!="], "(T, T) → Bool for equatable T", "scalar", NA, "compares empty shapes and products", &[], "Compare whole compatible values, including dense shapes and ordered product fields. Maps and sets compare by contents. Use equalEach for an elementwise mask.", CPU, None),
    entry!("order", ["left","right"], &["<","≤","<=",">","≥",">="], "(T, T) → Bool for ordered T; dense numeric operands → Array Bool", "scalar or broadcast shape", NA, "empty broadcast gives an empty mask", &["precondition"], "Order numbers, runes and strings or compare tuples lexicographically. Dense numeric comparisons are elementwise. A scalar comparison chain shares adjacent operands and stops on false.", CPU, None),
    entry!("if", ["condition","then","else"], &[], "(Bool, T, T) → T", "scalar", NA, "requires a condition and both arms", &[], "Evaluate the condition, then exactly one arm.", CPU, None),
    entry!("and", ["left","right"], &["∧","&&"], "(Bool, Bool) → Bool", "scalar", NA, "requires two operands", &[], "Evaluate the right operand only if the left is true.", CPU, None),
    entry!("or", ["left","right"], &["∨","||"], "(Bool, Bool) → Bool", "scalar", NA, "requires two operands", &[], "Evaluate the right operand only if the left is false.", CPU, None),
    entry!("where", ["mask","yes","no"], &[], "(Bool, T, T) → T", "scalar", NA, "requires three arguments", &[], "Evaluate mask, yes and no in source order before selecting.", CPU, None),
    entry!("quotient", ["numerator","denominator"], &[], "(Int, Int) → Int; (I64, I64) → I64", "scalar", NA, "requires two arguments", &["arithmetic"], "Truncate toward zero. A zero divisor and the smallest I64 divided by -1 fail.", CPU, None),
    entry!("quotientResult", ["numerator","denominator"], &[], "(Int, Int) → Result Int String; (I64, I64) → Result I64 String", "scalar", NA, "requires two arguments", &[], "Truncate toward zero, returning Err(\"DivisionByZero\") for zero or Err(\"Overflow\") for signed minimum divided by -1.", CPU, None),
    entry!("toU8", ["value"], &[], "numeric → U8", "scalar", NA, "requires an argument", &["arithmetic"], "Require an integer in 0..255.", CPU, None),
    entry!("toInt", ["value"], &[], "numeric → Int", "scalar", NA, "requires an argument", &["arithmetic"], "Require an integral result within the specified or signed 64-bit range.", CPU, None),
    entry!("toI64", ["value"], &[], "numeric → I64", "scalar", NA, "requires an argument", &["arithmetic"], "Require an integral result within the signed 64-bit range.", CPU, None),
    entry!("toF64", ["value"], &[], "numeric → F64", "scalar", NA, "requires an argument", &[], "The nearest binary64, ties to even.", CPU, None),
    entry!("toF32", ["value"], &[], "numeric → F32", "scalar", NA, "requires an argument", &["arithmetic"], "Round to binary32; reject nonfinite results.", CPU, None),
    entry!("frequencies", ["xs"], &["⊕⧻"], "Int[] → Counts; String → Map Rune Int; Seq K | Vec K _ → Map K Int", "one pair per distinct key", FIRST, "no pairs", &["arithmetic"], "Counts sum to the input length. The CPU scalar interpreter counts runes in text or hashable sequence elements; ⊕⧻ is the integer pipeline form.", CPU, Some(|| Op::Frequencies)),
    entry!("keysByCount", ["direction","counts"], &["⍏","⍖"], "(asc | desc, Counts) → Int[]", "one key per pair", FIRST, "[]", &[], "Stable by count; ⍏ asc, ⍖ desc.", CPU, None),
    entry!("take", ["k","xs"], &["↑"], "(Nat, Int[]) → Int[]", "k", ORDER, "[] for k=0; otherwise fails", &["bounds"], "Requires k ≤ length(xs).", CPU, None),
    entry!("selectRank", ["fraction","rounding","xs"], &[], "(p/q, lower | upper, Int[]) → Int", "scalar", "equal values interchangeable", "fails", &["bounds"], "Sorted index floor((p*n-1)/q) for lower, floor(p*n/q) for upper.", CPU, None),
    entry!("product", ["xs"], &["∏"], "Int[] → Int", "scalar", NA, "1", &["arithmetic","resource_limit"], "Checked left fold; no reassociation across overflow. Also accepts Seq Int and Seq F64 on CPU.", CPU, Some(|| Op::Product)),
    entry!("sum", ["xs"], &[], "Array T → T", "scalar", NA, "0", &["arithmetic","resource_limit"], "Logical-order fold on CPU; an I64 prefix must fit. Also accepts Seq on CPU.", MAP, Some(|| Op::Sum)),
    entry!("length", ["xs"], &[], "Int[] | F64[] | String | Bytes | Seq T | Map K V | Set K → Int; ranked Array T → T", "scalar", NA, "0", &[], "Counts sequence elements, Unicode scalars for String, bytes for Bytes, or entries for Map and Set.", CPU, Some(|| Op::Length)),
    entry!("vectorOnly", ["xs"], &[], "Vec T n → Vec T n; Seq T → Seq T", "unchanged", ORDER, "[]", &[], "Private std.stats primitive: its argument. A matrix is refused when the program is checked.", CPU, None),
    entry!("floatItems", ["xs"], &[], "Vec T n → Vec U n; Seq T → Seq U", "unchanged", ORDER, "[]", &[], "Private std.stats primitive: an Int item becomes the nearest F64, and an F32 or F64 stays as it is.", CPU, None),
    entry!("encodeUtf8", ["text"], &[], "String → Bytes", "byte sequence", NA, "[]", &[], "Encode without normalization.", CPU, None),
    entry!("decodeUtf8", ["bytes"], &[], "Bytes → Result String Utf8Error", "one result", NA, "Ok(\"\")", &[], "Preserve decoded scalars or return the zero-based byte offset of the first invalid UTF-8 sequence.", CPU, None),
    entry!("decodeUtf8Lossy", ["bytes"], &[], "Bytes → String", "scalar sequence", NA, "\"\"", &[], "Replace malformed UTF-8 with U+FFFD.", CPU, None),
    entry!("byteFind", ["needle", "view"], &[], "(Bytes, ViewData) → Option Int", "one view-relative offset", "first match", "empty needle matches at 0", &[], "Private std.bytes primitive: search an immutable byte range without materializing it.", CPU, None),
    entry!("bytePushChunk", ["chunk", "fragments"], &[], "(Bytes, Fragments) → Fragments", "one additional chunk reference", ORDER, "first chunk", &[], "Private std.bytes primitive: append a reference to a snapshot.", CPU, None),
    entry!("byteJoinChunks", ["used", "fragments"], &[], "(Int, Fragments) → Bytes", "used bytes", ORDER, "empty bytes", &[], "Private std.bytes primitive: materialize a bounded byte snapshot in append order.", CPU, None),
    entry!("bytePack", ["values"], &[], "Seq U8 → Bytes", "items", ORDER, "empty bytes", &[], "Private std.bytes primitive: store a sequence of byte values as Bytes.", CPU, None),
    entry!("byteUnpack", ["bytes"], &[], "Bytes → Seq U8", "items", ORDER, "[]", &[], "Private std.bytes primitive: read Bytes as a sequence of byte values.", CPU, None),
    entry!("byteDecodeChunk", ["carry", "chunk"], &[], "(Bytes, Bytes) → Result (String, Bytes) Int", "complete scalars and up to three carry bytes", ORDER, "preserve carry", &[], "Private std.bytes primitive: validate a UTF-8 chunk with its preceding unfinished scalar.", CPU, None),
    entry!("jsonLook", ["offset","limits","input"], &[], "(Int, Limits, Bytes | String) → Result Look LexError", "one cursor", ORDER, "end of input", &[], "Private std.json primitive: skip JSON whitespace and peek one Unicode scalar.", CPU, None),
    entry!("jsonToken", ["offset","limits","input"], &[], "(Int, Limits, Bytes | String) → Result Token LexError", "one token", ORDER, "Err", &[], "Private std.json primitive: read one bounded string, number or literal token.", CPU, None),
    entry!("jsonQuote", ["cap","text"], &[], "(Int, String) → Option (String, Int)", "one token", ORDER, "quoted empty string if it fits", &[], "Private std.json primitive: write one string token within a byte cap.", CPU, None),
    entry!("jsonByteLength", ["text"], &[], "String → Int", "scalar", NA, "0", &[], "Private std.json primitive: UTF-8 byte length without copying.", CPU, None),
    entry!("jsonPush", ["item","buffer"], &[], "(T, Buffer | Seq T) → Buffer | Seq T", "one additional item", ORDER, "singleton", &[], "Private std.json primitive: append to a member buffer or a bounded stack.", CPU, None),
    entry!("jsonRemember", ["key","buffer"], &[], "(String, Buffer) → Option Buffer", "one entry on success", ORDER, "singleton", &[], "Private std.json primitive: insert one decoded key if absent.", CPU, None),
    entry!("jsonFinish", ["sample","buffer"], &[], "(T, Buffer) → Seq T; (String, Buffer) → String", "materialized items", ORDER, "empty result", &[], "Private std.json primitive: materialize buffered members or join output fragments.", CPU, None),
    entry!("jsonEntry", ["index","object"], &[], "(Int, Map String T) → (String, T)", "one entry", ORDER, "requires an in-range entry", &[], "Private std.json primitive: read one map entry in insertion order.", CPU, None),
    entry!("sha256Hex", ["bytes"], &[], "Bytes → String", "64 lowercase hex digits", NA, "SHA-256 of empty bytes", &[], "Compute the SHA-256 digest of the original bytes.", CPU, None),
    entry!("toRunes", ["text"], &[], "String → Seq Rune", "one element per scalar", NA, "[]", &[], "Enumerate Unicode scalars in order.", CPU, None),
    entry!("fromRunes", ["runes"], &[], "Seq Rune → String", "scalar sequence", NA, "\"\"", &[], "Join scalars without normalization.", CPU, None),
    entry!("runeIds", ["alphabet","text"], &[], "(String, String) → Result (Seq Int) Int", "one id per rune or the first missing rune offset", ORDER, "Ok([]) for empty text", &[], "Encode each rune as its first zero-based index in alphabet, without normalization. An absent rune returns its zero-based offset in text.", CPU, None),
    entry!("graphemes", ["text"], &[], "String → Seq String", "one element per extended grapheme", NA, "[]", &[], "Segment extended grapheme clusters without normalization.", CPU, None),
    entry!("unicodeLower", ["text"], &[], "String → String", "scalar sequence", NA, "\"\"", &[], "Backing primitive for std.text.lower: Unicode 18.0.0 default full lowercase mapping, without locale tailoring or normalization.", CPU, None),
    entry!("unicodeUpper", ["text"], &[], "String → String", "scalar sequence", NA, "\"\"", &[], "Backing primitive for std.text.upper: Unicode 18.0.0 default full uppercasing, without locale tailoring or normalization.", CPU, None),
    entry!("unicodeIs", ["property", "rune"], &[], "(String, Rune) → Bool", "scalar", NA, "requires a rune", &["precondition"], "Private std.text primitive: test a rune for a Unicode property: letter, upper, lower or space.", CPU, None),
    entry!("intAnd", ["a", "b"], &[], "(Int, Int) → Int", "scalar", NA, "requires two arguments", &[], "Private std.bits primitive: the bits set in both whole numbers.", CPU, None),
    entry!("f64Call", ["name", "first", "second"], &[], "(String, F64, F64) → F64", "scalar", NA, "requires numbers", &["arithmetic"], "Private std.math primitive: exp, ln, power and the trigonometric functions. A function of one number reads only the second. A result that is not finite fails.", CPU, None),
    entry!("unicodeWords", ["text"], &[], "String → Seq String", "one element per nonempty token", ORDER, "[]", &[], "Backing primitive for std.text.words: split on Unicode 18.0.0 White_Space, retaining punctuation and spelling.", CPU, None),
    entry!("unicodeRune", ["code"], &[], "Int → Rune", "scalar", NA, "requires an argument", &["arithmetic"], "Private std.text primitive: the Unicode scalar with a number that std.text has checked.", CPU, None),
    entry!("unicodeTrim", ["text"], &[], "String → String", "scalar sequence", ORDER, "\"\"", &[], "Private std.text primitive: trim Unicode 18.0.0 White_Space from both ends.", CPU, None),
    entry!("unicodeNormalize", ["form", "text"], &[], "(Int, String) → String", "scalar sequence", ORDER, "\"\"", &[], "Private std.text primitive: apply one Unicode 18.0.0 normalization form.", CPU, None),
    entry!("unicodeScalarOffsets", ["text"], &[], "String → Seq Int", "one per scalar plus the terminal byte offset", ORDER, "[0]", &[], "Private std.text primitive: enumerate Unicode scalar boundaries in UTF-8 bytes.", CPU, None),
    entry!("unicodeGraphemeOffsets", ["text"], &[], "String → Seq Int", "one per extended grapheme plus the terminal byte offset", ORDER, "[0]", &[], "Private std.text primitive: enumerate Unicode 18.0.0 extended grapheme boundaries in UTF-8 bytes.", CPU, None),
    entry!("unicodeSliceBytes", ["start", "end", "text"], &[], "(Int, Int, String) → Option String", "one substring on scalar boundaries", ORDER, "Some(\"\") for 0..0", &[], "Private std.text primitive: check both byte endpoints before copying a substring.", CPU, None),
    entry!("regexSpans", ["limit", "pattern", "text"], &[], "(Int, String, String) → Seq (Seq (Option (Int, Int)))", "one item per match, each with one span per group", ORDER, "searches the empty text", &["precondition"], "Private std.regex primitive: byte spans of the first matches, or of all for limit 0. An invalid pattern fails.", CPU, None),
    entry!("f64FromDecimal", ["text"], &[], "String → Option F64", "scalar", NA, "None", &[], "Private std.text primitive: the binary64 nearest to a decimal spelling, or None if the text is not one or the number is not finite. The inverse of f\"{x}\".", CPU, None),
    entry!("unicodeSplitLiteral", ["separator", "text"], &[], "(String, String) → Seq String", "one piece per gap between matches", ORDER, "[\"\"] for a nonempty separator", &[], "Private std.text primitive: search and materialize pieces in one pass without copying a shrinking suffix.", CPU, None),
    entry!("unicodeJoinLiteral", ["separator", "pieces"], &[], "(String, Seq String) → String", "every piece, with one separator between two", ORDER, "\"\" for no pieces", &[], "Private std.text primitive: join pieces in one pass without copying a growing prefix.", CPU, None),
    entry!("index", ["value","offset"], &[], "String[Int] → Rune; Bytes[Int] → U8; (Seq T)[Int] → T", "one element", NA, "fails", &["bounds"], "Read a zero-based rune, byte, sequence element or leading-axis array element.", CPU, None),
    entry!("slice", ["start","end","value"], &[], "(Int, Int, T) → T for String, Bytes or Seq", "end minus start", NA, "0..0 succeeds", &["bounds"], "Use half-open rune, byte or sequence offsets.", CPU, None),
    entry!("stack", ["xs"], &[], "Seq T → Array scalar", "sequence length followed by element shape", ORDER, "requires known element shape", &["precondition"], "Build a dense array after checking that all element shapes match.", CPU, None),
    entry!("map", ["function","xs"], &[], "(T → T | Array T, Vec T n) → Array T", "leading extent n followed by result axes", ORDER, "no calls on an empty vector", &["bounds","resource_limit"], "Call a pure numeric function once per element, then stack its results. Use the interpreted overload for sequences and effectful callbacks.", CPU, None),
    entry!("mapRows", ["function","xs"], &[], "(Vec T n → T | Array T, Matrix T m n) → Array T", "leading extent m followed by result axes", ORDER, "no calls on a matrix with no rows", &["bounds","resource_limit"], "Call a pure numeric function once per row, then stack its results.", CPU, None),
    entry!("filter", ["keep","xs"], &[], "((T → Bool) | Seq Bool | Vec Bool _, Seq T | Vec T _) → Seq T | Vec T _", "fresh length", ORDER, "[] for an empty mask and input", &["precondition"], "Keep the elements for which a function returns true, or those at true positions of a mask. A mask must have the same length as the input.", CPU, None),
    entry!("fold", ["step","seed","xs"], &[], "((S, T) → S, S, Seq T | Array T) → S", "seed shape", ORDER, "returns seed", &["precondition"], "Apply a state transition in order to each sequence element or leading-axis cell. Stop at the first failure.", CPU, None),
    entry!("scan", ["step","seed","xs"], &[], "((S, T) → S, S, Seq T | Array T) → Seq S", "one state per input item", ORDER, "[]", &["precondition"], "Collect the successive states of a fold, excluding the seed.", CPU, None),
    entry!("iterate", ["step","count","seed"], &[], "(S → S, Int, S) → S", "seed shape", ORDER, "zero returns seed", &["precondition"], "Apply the step the given nonnegative number of times, stopping at the first failure.", CPU, None),
    entry!("foldWhile", ["step","seed","xs"], &[], "((S, T) → Transition S, S, Seq T | Array T) → S", "seed shape", ORDER, "returns seed", &["precondition"], "Continue(state) advances to the next item; Stop(state) returns immediately.", CPU, None),
    entry!("loopFuel", ["step","fuel","seed"], &[], "(S → Transition S R, Int, S) → Result R S", "seed shape in both cases", ORDER, "zero fuel returns Err(seed)", &["precondition"], "Call step at most fuel times. Stop(result) returns Ok(result); exhausting fuel returns Err(lastState). The result may have another type than the state.", CPU, None),
    entry!("loopDecreasing", ["step","initial"], &[], "(Int → Transition Int R, Int) → R", "scalar", ORDER, "checks the step at zero", &["precondition"], "Each Continue(next) requires 0 ≤ next < current. Stop(result) returns the result, of any type.", CPU, None),
    entry!("for", ["item","xs","body"], &[], "for item in Seq T | Array T, body: Unit", "Unit", ORDER, "returns Unit without executing the body", &[], "Bind the current item in the indented body and run it sequentially until exhausted or a step fails.", CPU, None),
    entry!("equalEach", ["lhs","rhs"], &[], "Two broadcastable dense operands → Array Bool", "broadcast shape", NA, "empty mask for an empty broadcast shape", &["precondition"], "Compare corresponding like-kind cells; one operand may be scalar. Use = for a single whole-value Boolean.", CPU, None),
    entry!("distinct", ["xs"], &[], "Seq K | Vec K _ → Seq K | Vec K _", "fresh length", FIRST, "[]", &[], "Keep the first occurrence of each hashable key. Floating-point values and products containing them are not keys.", CPU, None),
    entry!("mapFromEntries", ["entries"], &[], "Seq (K, V) → Map K V", "one entry per key", FIRST, "empty map", &[], "Use the last value and the first position for duplicate keys.", CPU, None),
    entry!("mapInsert", ["key","value","map"], &[], "(K, V, Map K V) → Map K V", "same size or one larger", FIRST, "one entry", &["precondition"], "Replace a key's value in place or append a new entry. Return the changed map.", CPU, None),
    entry!("mapRemove", ["key","map"], &[], "(K, Map K V) → Map K V", "same size or one smaller", ORDER, "empty map", &[], "Remove a key if present. Reinsertion appends.", CPU, None),
    entry!("mapGet", ["key","map"], &[], "(K, Map K V) → V", "one value", NA, "fails", &["precondition"], "Look up a key; an absent key fails.", CPU, None),
    entry!("mapEntries", ["map"], &[], "Map K V → Seq (K, V)", "one pair per entry", ORDER, "[]", &[], "Return entries in insertion order.", CPU, None),
    entry!("setFromItems", ["items"], &[], "Seq K | Vec K _ → Set K", "one entry per key", FIRST, "empty set", &[], "Keep one copy of each key in first-appearance order.", CPU, None),
    entry!("setInsert", ["key","set"], &[], "(K, Set K) → Set K", "same size or one larger", FIRST, "one entry", &[], "Append a key if absent; an existing key keeps its position.", CPU, None),
    entry!("setRemove", ["key","set"], &[], "(K, Set K) → Set K", "same size or one smaller", ORDER, "empty set", &[], "Remove a key if present. Reinsertion appends.", CPU, None),
    entry!("setItems", ["set"], &[], "Set K → Seq K", "one item per key", ORDER, "[]", &[], "Return keys in insertion order.", CPU, None),
    entry!("containsKey", ["key","table"], &[], "(K, Map K V | Set K) → Bool", "scalar", NA, "false", &[], "Test exact key membership.", CPU, None),
    entry!("serializeSorted", ["table"], &[], "Map K V | Set K → String", "JSON text", "sort by key", "\"[]\"", &[], "Encode map pairs or set keys in ascending key order, including nested maps and sets.", CPU, None),
    entry!("sortBy", ["keys","xs"], &[], "(T → K | Seq K | Vec K _, Seq T | Vec T _) → Seq T | Vec T _", "same as input", ORDER, "[] with no keys", &["precondition"], "Stable ascending order by a comparable key: the result of a function, or the item at the same place in a sequence.", CPU, None),
    entry!("isOk", ["result"], &[], "Result T E → Bool", "scalar", NA, "not applicable", &[], "Test whether a result is Ok.", CPU, None),
    entry!("randomKey", ["seed"], &[], "Int → RandomKey", "scalar", NA, "not applicable", &["precondition"], "Construct a numerical key from a nonnegative seed.", CPU, None),
    entry!("randomDerive", ["label", "key"], &[], "(Int | String, RandomKey) → RandomKey", "scalar", NA, "not applicable", &[], "Append a typed label to a numerical key.", CPU, None),
    entry!("randomSplit", ["count", "key"], &[], "(Int, RandomKey) → Seq RandomKey", "count", ORDER, "[]", &["precondition"], "Derive children labeled with consecutive Int values starting at zero.", CPU, None),
    entry!("randomInt", ["index", "bounds", "key"], &[], "(Int, (Int, Int), RandomKey) → Int", "scalar", NA, "not applicable", &["precondition"], "Draw an unbiased integer at an explicit logical index.", CPU, None),
    entry!("randomUnitF64", ["index", "key"], &[], "(Int, RandomKey) → F64", "scalar", NA, "not applicable", &["precondition"], "Draw a binary64 unit value at an explicit logical index.", CPU, None),
    entry!("randomSaveKey", ["key"], &[], "RandomKey → String", "scalar", NA, "not applicable", &[], "Encode a versioned numerical key.", CPU, None),
    entry!("randomRestoreKey", ["json"], &[], "String → RandomKey", "scalar", NA, "not applicable", &["precondition"], "Restore a versioned numerical key.", CPU, None),
    entry!("randomSeedKey", ["result"], &[], "Result RandomKey RandomSeedError → RandomKey", "scalar", NA, "not applicable", &["precondition"], "Extract a key from a successful system seed request.", CPU, None),
    entry!("ioTextOk", ["text"], &[], "String → Result String IOError", "scalar", NA, "not applicable", &[], "Wrap text as a successful I/O result.", CPU, None),
    entry!("utf8Or", ["fallback","result"], &[], "(String, Result String Utf8Error) → String", "scalar sequence", NA, "not applicable", &[], "Use decoded text or the supplied fallback. Both arguments are evaluated.", CPU, None),
    entry!("utf8ErrorOffset", ["result"], &[], "Result String Utf8Error → Int", "scalar", NA, "not applicable", &["precondition"], "Get the first malformed byte offset; requires a failed decode.", CPU, None),
    entry!("reverse", ["xs"], &[], "Int[] → Int[]; Seq T → Seq T", "n", "reverse order", "[]", &[], "Reversing twice is identity.", CPU, Some(|| Op::Reverse)),
    entry!("positive", ["xs"], &[], "Int[] → Int[]", "at most n", ORDER, "[]", &[], "Keep elements strictly greater than zero.", CPU, Some(|| Op::Positive)),
    entry!("sort", ["xs"], &[], "Int[] → Int[]; Seq T → Seq T for ordered T", "same as input", ORDER, "[]", &[], "Nondecreasing permutation; idempotent.", CPU, Some(|| Op::Sort)),
    entry!("abs", ["xs"], &[], "Array T → Array T", "same", NA, "empty", &["arithmetic","resource_limit"], "The smallest I64 overflows.", MAP, None),
    entry!("sign", ["xs"], &[], "Array T → Array T", "same", NA, "empty", &[], "Elementwise sign.", CPU, None),
    entry!("lagDiff", ["k","xs"], &[], "(Nat, Int[]) → Int[]", "max(n-k,0)", NA, "[]", &["arithmetic","resource_limit"], "x[i+k] minus x[i]; k positive.", CPU, None),
    entry!("windowSum", ["k","xs"], &[], "(Nat, Int[]) → Int[]", "max(n-k+1,0)", NA, "[]", &["arithmetic","resource_limit"], "Ordered sum of each full window; k positive.", CPU, None),
    entry!("rowSum", ["k","xs"], &[], "(Nat, Int[]) → Int[]", "floor(n/k)", NA, "[]", &["arithmetic","resource_limit"], "Sum disjoint complete rows; k positive.", CPU, None),
    entry!("scanSum", ["xs"], &[], "Int[] → Int[]", "n", NA, "[]", &["arithmetic","resource_limit"], "Inclusive checked prefix sums.", CPU, None),
    entry!("add", ["left","right"], &["+"], "(T, T) → T", "broadcast", NA, "empty broadcast gives empty", &["arithmetic","bounds","resource_limit"], "Elementwise checked addition.", MAP, None),
    entry!("subtract", ["left","right"], &["-","−"], "(T, T) → T", "broadcast", NA, "empty broadcast gives empty", &["arithmetic","bounds","resource_limit"], "Left minus right.", MAP, None),
    entry!("multiply", ["left","right"], &["*","×","²"], "(T, T) → T", "broadcast", NA, "empty broadcast gives empty", &["arithmetic","bounds","resource_limit"], "Elementwise checked multiplication; ² repeats the operand.", MAP, None),
    entry!("divide", ["numerator","denominator"], &["/","÷"], "(numeric, numeric) → floating", "broadcast", NA, "empty broadcast gives empty", &["arithmetic","bounds"], "Floating-point division; nonfinite results fail.", MAP, None),
    entry!("indexed_sum", ["expression"], &["∑"], "indexed Int → Int", "scalar", NA, "0", &["arithmetic","resource_limit"], "Sum over the index domain.", CPU, None),
    entry!("sqrt", ["x"], &[], "Array Float → Array Float", "same", NA, "empty", &["arithmetic"], "Principal square root; negatives fail. Also accepts one F64 or F32.", MAP, None),
    entry!("exp", ["x"], &[], "Array F64 → Array F64", "same", NA, "empty", &["arithmetic"], "Elementwise natural exponential.", CPU, None),
    entry!("transpose", ["x"], &[], "Array T → Array T", "swap last two axes", NA, "preserve zero extents", &["bounds"], "Applying twice is identity.", MAP, None),
    entry!("swapAxes", ["i","j","x"], &[], "(Axis, Axis, Array T) → Array T", "swap i and j", NA, "preserve zero extents", &["bounds"], "Applying twice is identity.", MAP, None),
    entry!("sliceAxis", ["axis","start","end","x"], &[], "(Axis, Nat, Nat, Array T) → Array T", "set axis extent to end - start", NA, "empty ranges preserve rank", &["bounds"], "Share storage for the half-open interval [start,end).", CPU, None),
    entry!("compact", ["x"], &[], "Array T → Array T", "preserve shape", NA, "preserve zero extents", &[], "Copy exactly the logical elements in row-major order.", CPU, None),
    entry!("flatten", ["x"], &[], "Array T → Vec T", "element count", NA, "[]", &[], "Preserve logical order.", CPU, None),
    entry!("reshape", ["shape","x"], &[], "(Shape, Array T) → Array T", "requested shape", NA, "requires zero elements in result", &["bounds","resource_limit"], "Preserve element count and logical order.", MAP, None),
    entry!("sumAxis", ["axis","x"], &[], "(Axis, Array T) → Array T", "remove axis", NA, "zero per empty reduction", &["bounds","arithmetic","resource_limit"], "Independent sums along the axis.", CPU, None),
    entry!("matmul", ["a","b"], &["@"], "(Array T, Array T) → Array T", "[...,m,k] @ [...,k,n] → [...,m,n]", NA, "zero for empty contraction", &["bounds","arithmetic","resource_limit"], "Contract the shared axis.", MATRIX, None),
    entry!("einsum", ["a"], &[], "Array T → Array T", "output labels", NA, "zero for empty contraction", &["bounds","arithmetic","resource_limit"], "Sum omitted labels.", CPU, None),
    entry!("einsum", ["a","b"], &[], "(Array T, Array T) → Array T", "output labels", NA, "zero for empty contraction", &["bounds","arithmetic","resource_limit"], "Multiply then sum omitted labels; matrix patterns lower to matmul.", MATRIX, None),
    entry!("softmax", ["axis","x"], &[], "(Axis, Array Float) → Array Float", "same", NA, "requires nonempty axis", &["bounds","arithmetic"], "Normalize exponentials along the axis.", TREE, None),
    entry!("layerNorm", ["axis","x"], &[], "(Axis, Array Float) → Array Float", "same", NA, "requires nonempty axis", &["bounds","arithmetic"], "Normalize each slice along the axis.", MAP, None),
    entry!("causalSoftmax", ["scores"], &[], "Array F32 → Array F32", "square trailing axes", NA, "no rows give no outputs", &["bounds","arithmetic"], "Mask future positions.", TREE, None),
    entry!("attention", ["queries","keys","values"], &[], "(Array F64, Array F64, Array F64) → Array F64", "query shape with value depth", NA, "requires nonempty depth and keys", &["bounds","arithmetic"], "Scaled dot-product attention.", CPU, None),
    entry!("embedding", ["weights","ids"], &[], "(Matrix F32, Vec F32) → Matrix F32", "one row per ID", ORDER, "no IDs give no rows", &["bounds"], "Gather weight rows by integer-valued IDs.", MAP, None),
    entry!("crossEntropy", ["logits","labels"], &[], "(Matrix F32, Vec F32) → Vec F32", "one loss per row", NA, "no rows give no losses", &["bounds","arithmetic"], "Negative log probability of the labeled class.", TREE, None),
    entry!("grad", ["loss","target"], &[], "(Float, Array Float) → Array Float", "target shape", NA, "empty target gives empty gradient", &["arithmetic","resource_limit"], "First derivative of scalar loss with respect to an input.", MAP, None),
    entry!("pair", ["first","second"], &[], "(A, B) → Pair A B", "two fields", NA, "preserve empty fields", &[], "Project by first or second.", CPU, None),
    entry!("Some", ["value"], &["some"], "T → Option T", "one payload", NA, "an empty value is present", &[], "Wrap a present value.", CPU, None),
    entry!("getOr", ["option","fallback"], &[], "(Option T, T) → T; (Result T E, T) → T", "payload shape", NA, "None or Err selects fallback", &[], "Return the payload when present, or the fallback for None or Err. Both arguments are evaluated.", CPU, None),
    entry!("None", [], &["none"], "() → Option T", "no payload", NA, "absent", &[], "Construct an absent value.", CPU, None),
    entry!("Ok", ["value"], &[], "T → Result T E", "one payload", NA, "not applicable", &[], "Construct a successful result.", CPU, None),
    entry!("Err", ["error"], &[], "E → Result T E", "one payload", NA, "not applicable", &[], "Construct a recoverable error.", CPU, None),
    entry!("discard", ["result"], &[], "Result T E → Unit", "scalar", NA, "not applicable", &[], "Explicitly consume a result of either variant.", CPU, None),
    entry!("mapErr", ["mapper", "result"], &[], "((E → F), Result T E) → Result T F", "one payload", NA, "not applicable", &[], "Evaluate the mapper only for Err and wrap its value as the new error.", CPU, None),
    Primitive {
        simulation: "depends on callback",
        ..entry!("map", ["mapper", "items"], &[], "((T → U), Seq T | Vec T _) → Seq U", "same length as input", ORDER, "[]", &[], "Invoke the mapper in logical order, preserving its effects and stopping on the first checked failure.", &["interpreter"], None)
    },
    entry!("parMap", ["mapper", "items"], &[], "((T → U), Seq T | Vec T _) → Seq U", "same length as input", ORDER, "[]", &[], "Invoke a pure mapper on CPU workers, preserving output order and earliest logical failure.", &["interpreter"], None),
    entry!("parSum", ["items"], &[], "Seq Int | Vec Int _ → Int", "scalar", ORDER, "0", &["arithmetic","resource_limit"], "Sum integers on CPU workers with validation of every original checked prefix.", &["interpreter"], None),
    entry!("tryFold", ["step", "seed", "items"], &[], "((S × T → Result S E), S, Seq T) → Result S E", "one result", ORDER, "Ok(seed)", &[], "Update state in order and stop at the first Err or checked failure.", CPU, None),
    entry!("streamFrom", ["items"], &[], "(Seq T) → Stream T Never", "one continuation", ORDER, "empty stream", &[], "Move through already evaluated items only when requested.", CPU, None),
    entry!("unfoldStream", ["step", "initial"], &[], "((S → Result (Option (T,S)) E), S) → Stream T E", "one continuation", ORDER, "end on Ok(None)", &[], "Capture the callback now and invoke it once per pull.", CPU, None),
    entry!("mapStream", ["mapper", "stream"], &["precondition"], "((T → Result U E), Stream T E) → Stream U E", "one continuation", ORDER, "end follows upstream", &[], "Move the upstream continuation and invoke the mapper only after a yielded item.", CPU, None),
    entry!("takeUpTo", ["bound", "stream"], &["precondition"], "(Int, Stream T E) → Result (Seq T) E", "at most bound items", ORDER, "Ok([]) at end or zero bound", &[], "Consume a stream with a nonnegative bound, without reading beyond it.", CPU, None),
    entry!("unicodeWordFrequencies", ["limits", "chunks"], &["precondition"], "((Int, Int, Int), Stream Bytes IOError) → Result (Result (Map String Int) Bool) IOError", "one chunk and bounded word carry", ORDER, "Ok(Ok(empty map))", &[], "Private std.text consumer: count lowercase whitespace-delimited words in strict UTF-8, subject to byte, word and distinct-key limits.", CPU, None),
    entry!("cancelStream", ["stream"], &["precondition"], "(Stream T E) → Unit", "one unit", ORDER, "not applicable", &[], "Drop the continuation without pulling.", CPU, None),
    scoped_entry!("scope", ["body"], "(Unit → T) → T", &["diagnostic","resource_limit"], "Run the body and join all children before returning.", &["task.schedule"], "cooperative scalar scheduler"),
    scoped_entry!("spawn", ["body","rights"], "(Unit → T, Seq String) → Task T", &["precondition","resource_limit"], "Queue a child with at most the caller's delegated rights.", &["task.schedule"], "cooperative scalar scheduler"),
    scoped_entry!("join", ["ticket"], "Task T → Option T", &["precondition","diagnostic"], "Consume the owning ticket and observe the child outcome.", &["task.schedule"], "cooperative scalar scheduler"),
    scoped_entry!("cancel", ["ticket"], "Task T → Unit", &["precondition"], "Request cooperative cancellation; the owner can still join.", &["task.schedule"], "cooperative scalar scheduler"),
    scoped_entry!("yield", [], "() → Unit", &["resource_limit"], "Give the next runnable child a turn.", &["task.schedule"], "cooperative scalar scheduler"),
    scoped_entry!("both", ["left","right","rights"], "(Unit → A, Unit → B, Seq String) → (A, B)", &["precondition","resource_limit","diagnostic"], "Start and join two children; preserve left and right result positions.", &["task.schedule"], "cooperative scalar scheduler"),
    scoped_entry!("bothUntil", ["left","right","rights","deadline"], "(Unit → A, Unit → B, Seq String, Instant) → Option (A, B)", &["precondition","resource_limit","diagnostic","host_operation"], "Join both children strictly before the monotonic deadline.", &["task.schedule","time.monotonic","time.timer"], "cooperative scalar scheduler"),
    scoped_entry!("mapConcurrent", ["limit","body","items","rights"], "(Int, A → B, Seq A, Seq String) → Seq B", &["precondition","resource_limit","diagnostic"], "Bound active children and collect their results in input order.", &["task.schedule"], "cooperative scalar scheduler"),
    scoped_entry!("mapConcurrentUntil", ["limit","body","items","rights","deadline"], "(Int, A → B, Seq A, Seq String, Instant) → Option (Seq B)", &["precondition","resource_limit","diagnostic","host_operation"], "Map in input order; cancel unfinished children at the monotonic deadline.", &["task.schedule","time.monotonic","time.timer"], "cooperative scalar scheduler"),
    scoped_entry!("channel", ["capacity","sample"], "(Int, T) → ⟨sender: Sender T ∥ receiver: Receiver T⟩", &["precondition","resource_limit"], "Allocate a bounded scope-owned FIFO with the sample's message type.", &["task.schedule"], "cooperative scalar scheduler"),
    scoped_entry!("send", ["sender","value"], "(Sender T, T) → Result Unit T", &["diagnostic","precondition","unsupported_target"], "Wait for capacity; return the unsent value on close.", &["task.schedule"], "cooperative scalar scheduler"),
    scoped_entry!("receive", ["receiver"], "Receiver T → Option T", &["diagnostic","precondition","unsupported_target"], "Wait for a value or the end of a drained FIFO.", &["task.schedule"], "cooperative scalar scheduler"),
    scoped_entry!("closeSend", ["sender"], "Sender T → Unit", &["precondition"], "Close sends and let the receiver drain committed values.", &["task.schedule"], "cooperative scalar scheduler"),
    scoped_entry!("closeReceive", ["receiver"], "Receiver T → Unit", &["precondition"], "Close reception, release queued values and wake waiting senders.", &["task.schedule"], "cooperative scalar scheduler"),
    scoped_entry!("fileChannel", ["capacity"], "Int → ⟨sender: Sender OwnedFile ∥ receiver: Receiver OwnedFile⟩", &["precondition","resource_limit"], "Allocate a FIFO that transfers owned file handles.", &["task.schedule"], "cooperative scalar scheduler"),
    scoped_entry!("openFile", ["path"], "String | Path → Result OwnedFile IOError", &["precondition","missing_provider","host_abort"], "Open a read handle owned by the current task scope.", &["task.schedule","fs.readFile"], "cooperative scalar scheduler"),
    scoped_entry!("readFile", ["file","count"], "OwnedFile × Int → Result Bytes IOError", &["precondition","missing_provider","host_abort"], "Read from a handle still owned by the calling task.", &["task.schedule","fs.readFile"], "cooperative scalar scheduler"),
    scoped_entry!("joinUntil", ["ticket","deadline"], "(Task T, Instant) → ⟨value: Option T ∥ timedOut: Bool ∥ tied: Bool⟩", &["precondition","missing_provider","host_operation","host_abort"], "When completion and deadline are ready together, join the child. On timeout cancel and join it.", &["task.schedule","time.monotonic","time.timer"], "cooperative scalar scheduler"),
    scoped_entry!("receiveUntil", ["receiver","deadline"], "(Receiver T, Instant) → ⟨value: Option T ∥ timedOut: Bool ∥ tied: Bool⟩", &["precondition","missing_provider","host_operation","host_abort"], "When a receive and deadline are ready together, commit the receive.", &["task.schedule","time.monotonic","time.timer"], "cooperative scalar scheduler"),
    scoped_entry!("drainUntil", ["receiver","deadline"], "(Receiver T, Instant) → ⟨value: Seq T ∥ timedOut: Bool ∥ tied: Bool⟩", &["precondition","missing_provider","host_operation","host_abort"], "Stop intake, drain queued ordinary values in order until the deadline, then close reception.", &["task.schedule","time.monotonic","time.timer"], "cooperative scalar scheduler"),
    native_scoped_entry!("nanoseconds", ["value"], "Int → Duration", &[], "Construct signed nanoseconds.", &[], "pure"),
    native_scoped_entry!("milliseconds", ["value"], "Int → Duration", &["arithmetic"], "Convert using 1ms = 1,000,000ns.", &[], "pure"),
    native_scoped_entry!("seconds", ["value"], "Int → Duration", &["arithmetic"], "Convert using 1s = 1,000ms.", &[], "pure"),
    native_scoped_entry!("asNanoseconds", ["value"], "Duration → Int", &[], "Return the exact signed count.", &[], "pure"),
    native_scoped_entry!("addDuration", ["left","right"], "Duration × Duration → Duration", &["arithmetic"], "Checked duration addition.", &[], "pure"),
    native_scoped_entry!("subtractDuration", ["left","right"], "Duration × Duration → Duration", &["arithmetic"], "Checked duration subtraction.", &[], "pure"),
    native_scoped_entry!("after", ["start","delay"], "Instant × Duration → Instant", &["arithmetic"], "Offset in the same monotonic domain.", &[], "pure"),
    native_scoped_entry!("since", ["later","earlier"], "Instant × Instant → Duration", &["precondition","arithmetic"], "Signed difference; reject different clock domains.", &[], "pure"),
    native_scoped_entry!("reached", ["now","deadline"], "Instant × Instant → Bool", &["precondition"], "True at or after the deadline in the same clock domain.", &[], "pure"),
    native_scoped_entry!("fromUnixNanoseconds", ["value"], "Int → Timestamp", &[], "Construct a timestamp relative to the Unix epoch.", &[], "pure"),
    native_scoped_entry!("unixNanoseconds", ["value"], "Timestamp → Int", &[], "Return the signed count relative to the Unix epoch.", &[], "pure"),
    native_scoped_entry!("formatTimestamp", ["value","zone","rules"], "Timestamp × String × String → String", &["precondition"], "Format with an explicit zone and the pinned fixed-offset-v1 rules.", &[], "pure"),
    native_scoped_entry!("monotonicNow", [], "() → Instant", &["missing_provider","host_operation","host_abort","arithmetic"], "Read a monotonic clock in its own domain.", &["time.monotonic"], "virtual clock"),
    native_scoped_entry!("wallNow", [], "() → Timestamp", &["missing_provider","host_operation","arithmetic"], "Read signed Unix nanoseconds from the bound wall clock.", &["time.wall"], "virtual clock"),
    native_scoped_entry!("sleep", ["delay"], "Duration → Unit", &["missing_provider","host_operation","precondition","arithmetic"], "Require a nonnegative duration and the timer grant.", &["time.timer"], "virtual clock"),
    native_scoped_entry!("sleepUntil", ["deadline"], "Instant → Unit", &["missing_provider","host_operation","precondition","host_abort","arithmetic"], "Wait until a deadline in the provider's monotonic domain.", &["time.timer"], "virtual clock"),
    scoped_entry!("fromText", ["text"], "String → Path", &[], "Encode text in the platform's native path representation.", &[], "pure"),
    scoped_entry!("fromNative", ["value"], "NativeString → Path", &[], "Retain the original native name.", &[], "pure"),
    scoped_entry!("join", ["base","child"], "Path × Path → Result Path IOError", &[], "Reject a rooted child or platform prefix.", &[], "pure"),
    scoped_entry!("display", ["path"], "Path → String", &[], "Display a path, replacing invalid text.", &[], "pure"),
    scoped_entry!("decode", ["value"], "NativeString → Result String IOError", &[], "Decode native text without replacement.", &[], "pure"),
    scoped_entry!("args", [], "() → Result (Seq NativeString) IOError", &["missing_provider","host_abort"], "Return application arguments without the executable.", &["cli.args"], "ArgumentsV1"),
    scoped_entry!("get", ["name"], "String → Result (Option NativeString) IOError", &["missing_provider","host_abort"], "Distinguish an absent authorized name from denial.", &["env.get"], "EnvironmentV1"),
    scoped_entry!("print", ["text"], "String → Result Unit IOError", &["missing_provider","host_abort"], "Write and flush a line to stdout.", &["io.stdout"], "StdoutV1"),
    scoped_entry!("printError", ["text"], "String → Result Unit IOError", &["missing_provider","host_abort"], "Write and flush a line to stderr.", &["io.stderr"], "StderrV1"),
    scoped_entry!("tryPrint", ["text"], "String → Result Unit IOError", &["missing_provider","host_abort"], "Write and flush a line to stdout.", &["io.stdout"], "StdoutV1"),
    scoped_entry!("printOrFail", ["text"], "String → Unit", &["missing_provider","host_operation","host_abort"], "Write and flush a line to stdout; stop on error.", &["io.stdout"], "StdoutV1"),
    scoped_entry!("std.net.resolve", ["host","port"], "String × Int → Result (Seq String) IOError", &["missing_provider"], "Resolve a granted host and port to a bounded list of numeric endpoints.", &["net.resolve"], "bound transport"),
    scoped_entry!("std.net.connect", ["endpoint"], "String → Result NetHandle IOError", &["missing_provider"], "Connect to an explicitly granted numeric TCP endpoint.", &["net.connect"], "bound transport"),
    scoped_entry!("std.net.listen", ["endpoint"], "String → Result NetHandle IOError", &["missing_provider"], "Listen at an explicitly granted numeric TCP endpoint.", &["net.listen"], "bound transport"),
    scoped_entry!("std.net.accept", ["listener"], "NetHandle → Result NetHandle IOError", &["missing_provider"], "Accept one bounded wait on this listener.", &["net.listen"], "bound transport"),
    scoped_entry!("std.net.read", ["connection","limit"], "NetHandle × Int → Result Bytes IOError", &["missing_provider"], "Read at most the requested byte count from the stream.", &["net.stream"], "bound transport"),
    scoped_entry!("std.net.write", ["connection","bytes"], "NetHandle × Bytes → Result Unit IOError", &["missing_provider"], "Write all bytes in order or close on failure.", &["net.stream"], "bound transport"),
    scoped_entry!("std.net.close", ["handle"], "NetHandle → Result Unit IOError", &["missing_provider"], "Close a run-owned socket or pending reply.", &["net.stream"], "bound transport"),
    scoped_entry!("std.http.get", ["url","maxBytes"], "String × Int → Result (⟨status: Int ∥ body: Bytes⟩) IOError", &["missing_provider"], "Bound HTTP reads and independently authorize every redirect.", &["net.connect","net.resolve"], "bound transport"),
    scoped_entry!("std.http.receive", ["connection","maxBytes"], "NetHandle × Int → Result (⟨method: String ∥ target: String ∥ body: Bytes ∥ reply: NetHandle⟩) IOError", &["missing_provider"], "Consume an accepted connection to read a bounded HTTP request.", &["net.stream"], "bound transport"),
    scoped_entry!("std.http.respond", ["reply","status","body"], "NetHandle × Int × Bytes → Result Unit IOError", &["missing_provider"], "Consume the reply handle and send one final response.", &["net.stream"], "bound transport"),
];

pub fn find(name: &str) -> impl Iterator<Item = &'static Primitive> + '_ {
    PRIMITIVES
        .iter()
        .filter(move |p| p.name == name || p.glyphs.contains(&name))
}

pub(crate) fn unary(name: &str) -> Option<Op> {
    PRIMITIVES
        .iter()
        .find(|p| p.name == name)?
        .lower
        .map(|f| f())
}

pub fn entries(name: Option<&str>) -> Result<Vec<&'static Primitive>, String> {
    Ok(match name {
        Some(name) => {
            let rows: Vec<_> = find(name).collect();
            if rows.is_empty() {
                return Err(format!("unknown primitive: {name}"));
            }
            rows
        }
        None => PRIMITIVES.iter().collect(),
    })
}

pub fn query(name: Option<&str>) -> Result<Value, String> {
    let rows = entries(name)?;
    Ok(json!({"schema_version":1,"edition":EDITION,"primitives":rows}))
}

impl Op {
    pub(crate) fn primitive(&self) -> Option<&'static Primitive> {
        let name = match self {
            Op::KeysByCount { .. } => "keysByCount",
            Op::SelectRank(_) => "selectRank",
            _ => self.operation(),
        };
        find(name).next()
    }
}

impl Graph {
    pub fn primitive_plan(&self) -> Value {
        self.slot_catalogue(|_, node| node.op.primitive())
    }

    pub(crate) fn slot_catalogue(
        &self,
        lookup: impl Fn(usize, &crate::Node) -> Option<&'static Primitive>,
    ) -> Value {
        slot_catalogue(
            self.nodes
                .iter()
                .enumerate()
                .map(|(i, node)| (node.line, lookup(i, node))),
        )
    }
}

pub(crate) fn slot_catalogue(
    slots: impl Iterator<Item = (usize, Option<&'static Primitive>)>,
) -> Value {
    let slots = slots
        .enumerate()
        .map(|(i, (line, primitive))| json!({"slot":i+1,"line":line,"primitive":primitive}))
        .collect::<Vec<_>>();
    json!({"schema_version":1,"edition":EDITION,"slots":slots})
}
