// Every program and command shown on the site. `bun run record` runs each one
// with the real `tessera` and saves its output in outputs.json;
// `bun run check` fails if any output has changed.
//
//   files   the programs, by name
//   show    which file, or list of files, to print above the output (null for none)
//   args    the command, without "tessera"
//   stdin   its input
//   keep    print only the matching lines, labelled "trimmed"
//   pick    build the shown text from the output (for JSON reports)
//   exit    the expected exit code: 0 if absent, null if it doesn't matter
//   lean    needs Lean, so it is recorded only where Lean is installed and
//           gets no Run button
//   live    false when the browser can't run it

const PATIENT = `pub opaque type Ssn ← Private(String)

pub ssn(digits: String) → Result Ssn String ←
  if length(digits) = 9 then Ok(Private(digits)) else Err("an SSN has 9 digits")

pub lastFour(number: Ssn) → String ←
  match number
    Private(digits) → slice(5, 9, digits)
`;
const PODIUM = `podium(times) ←
  times → sort → take 3
`;
const SPEC = (extra, body) => `pub podium(times)
  spec
    requires times length ≥ 3
    ensures result length = 3
    ensures result smallest-of times
${extra}  ← ${body}
`;
const ORDERED = "    ensures result nondecreasing\n";
// The annotated program on the landing page, with clauses added to its spec.
const TIMES = (...clauses) => {
  const body = `  total ← sum times
  ⟨ average: total ÷ length times
    fastest: times → sort → take 3
    common: frequencies times → keysByCount(desc) → take 3 ⟩
`;
  if (!clauses.length) return `report(times) ←\n${body}`;
  return `report(times)\n  spec\n${clauses.map((clause) => `    requires times ${clause}\n`).join("")}  ←\n${body.replace(/^/gm, "  ").trimEnd()}\n`;
};
export const NOTES = TIMES();
const noted = (...clauses) => ({ files: { "report.tes": TIMES(...clauses) }, args: "check report.tes --find-failure --no-lean", exit: null });
export const DAY1 = `solve(xs) ←
  counts ← frequencies xs
  ⟨ most:  counts → keysByCount(desc) → take 3 → product
    least: counts → keysByCount(asc)  → take 3 → product ⟩
`;
export const REPORT = `report(xs) ←
  big ← positive xs
  ⟨ count:  length big
    spread: ∑i,j (big[i] - big[j])²
    top:    big → sort → reverse → take 3 ⟩
`;

export const ORDER = `type State ← Pending() | Authorized(Bool) | Shipping(Bool) | Shipped() | DuplicateShipment() | Cancelled()
type Event ← Authorize() | Confirm() | RequestShip() | Dispatched() | Cancel()
type Command ← Dispatch()
type Rejection ← UnexpectedEvent()
type Change ← ⟨state: State ∥ commands: Seq Command⟩
type Decision ← Result (Option Change) Rejection

initial() : () → State ← Pending()

terminal(state) : State → Bool ←
  match state
    Shipped → true
    DuplicateShipment → true
    Cancelled → true
    _ → false

neverTwice(state) : State → Bool ←
  match state
    DuplicateShipment → false
    _ → true

# The bug: a second request after shipping sends the order again.
step(state, event) : State × Event → Decision ←
  match (state, event)
    (Shipped, RequestShip) → accept(Shipping(true), [Dispatch()])
    _ → stepFixed(state, event)

stepFixed(state, event) : State × Event → Decision ←
  match (state, event)
    (Pending, Authorize) → accept(Authorized(false), [])
    (Pending, Cancel) → accept(Cancelled(), [])
    (Authorized(false), Confirm) → accept(Authorized(true), [])
    (Authorized(true), RequestShip) → accept(Shipping(false), [Dispatch()])
    (Shipping(false), Dispatched) → accept(Shipped(), [])
    (Shipping(true), Dispatched) → accept(DuplicateShipment(), [])
    (Shipped, RequestShip) → Ok(None())
    _ → Err(UnexpectedEvent())

accept(state, commands) : State × Seq Command → Decision ←
  Ok(Some(⟨state: state ∥ commands: commands⟩))
`;

const LOAD = `use std.fs (readText)

pub main(path) : String → String
  effects
    fs.read
  ← readText(path)
`;

const VARIANTS = (last) => `type State ← Pending() | Authorized(Int) | Shipped(String)
type Event ← Authorize(Int) | Dispatched(String)

step(state, event) : State × Event → Result State String ←
  match (state, event)
    (Pending, Authorize(id)) → Ok(Authorized(id))
    (Authorized(_), Dispatched(tracking)) → Ok(Shipped(tracking))
    ${last}

main() : () → Result State String ← step(Pending(), Authorize(7))
`;

/** Find the first value anywhere in a JSON report that passes a test. */
function find(node, test) {
  if (!node || typeof node !== "object") return undefined;
  if (test(node)) return node;
  for (const value of Object.values(node)) {
    const hit = find(value, test);
    if (hit) return hit;
  }
}

const invariant = (text) => {
  const report = JSON.parse(text);
  const lines = [`status: ${find(report, (n) => n.reachable?.status).reachable.status}`];
  const history = find(report, (n) => Array.isArray(n) && n[0]?.event && n[0]?.to);
  if (history) lines.push(...history.map((s) => `  ${s.event.replace("()", "")} → ${s.to.replace("()", "")}`));
  return lines.join("\n");
};

// What each wait saves, in the order the waits appear in the program.
const saved = (text) => {
  const { continuations } = JSON.parse(text);
  const source = examples.durable.files["order.tes"];
  return Object.entries(continuations)
    .sort(([a], [b]) => source.indexOf(a) - source.indexOf(b))
    .map(([wait, { fields }]) => {
      const names = Object.keys(fields).map((name) => name.replace("arg:0", "request").replace("local:", ""));
      return `${wait} saves ${names.join(", ")}`;
    })
    .join("\n");
};

// One agent session: each request on its own line, then the answers.
const CALLS = [
  ["open", { text: PODIUM }],
  ["run", { revision: 1, input: [61, 58, 64, 57, 60] }],
  ["spec", { spec: SPEC("", "?") }],
  ["run", { revision: 1, input: [61, 58] }],
];
const frame = (method, params, id) => {
  const body = JSON.stringify({ jsonrpc: "2.0", id, method: `tessera/${method}`, params });
  return `Content-Length: ${new TextEncoder().encode(body).length}\r\n\r\n${body}`;
};
const replies = (text) =>
  text
    .split(/Content-Length: \d+\r\n\r\n/)
    .filter(Boolean)
    .map((body, i) => {
      const { result, error } = JSON.parse(body);
      const [method, params] = CALLS[i];
      const answer = error
        ? { class: error.data.class, message: error.message, counts: error.data.counts }
        : { open: { revision: result.revision, signature: result.signature }, run: { fields: result.fields }, spec: result }[method];
      const sent = JSON.stringify(params).replace(JSON.stringify(PODIUM), '"podium(times) ← …"').replace(/"spec":".*"/, '"spec":"pub podium(times) …"');
      return `→ tessera/${method} ${sent}\n← ${JSON.stringify(answer)}`;
    })
    .join("\n\n");

const MACHINE = "--max-depth 8 --max-steps 200";
const DIFFERENCE = /^Counterexample|^ {2}(reference|candidate)/;

export const examples = {
  // Reading and running
  run: { files: { "podium.tes": PODIUM }, args: "run podium.tes -", stdin: "61 58 64 57 60" },
  inspect: { files: { "podium.tes": PODIUM }, show: null, args: "inspect podium.tes -", stdin: "61 58 64 57 60" },
  "short-input": { files: { "podium.tes": PODIUM }, show: null, args: "run podium.tes -", stdin: "61 58", exit: 1 },
  report: { files: { "report.tes": REPORT }, args: "inspect report.tes -", stdin: "5 -2 9 1 7" },
  day1: { files: { "day1.tes": DAY1 }, args: "run day1.tes -", stdin: "5 5 2 3 3 3 1 7" },
  glyphs: {
    files: { "day1.tes": "solve ← ⟨most: ∏ ↑3 ⍖ ∥ least: ∏ ↑3 ⍏⟩ ⊕⧻\n" },
    args: "inspect day1.tes -",
    stdin: "5 5 2 3 3 3 1 7",
  },
  "find-failure": {
    files: { "summary.tes": "summary(xs) ←\n  big ← positive xs\n  ⟨ count:   length big\n    average: sum big ÷ length big ⟩\n" },
    args: "check summary.tes --find-failure --no-lean",
    exit: null,
  },

  // Trust
  "spec-loose": { files: { "podium.tes": SPEC("", "?") }, args: "spec podium.tes", exit: null },
  "spec-tight": { files: { "podium.tes": SPEC(ORDERED, "?") }, args: "spec podium.tes" },
  "spec-median": {
    files: {
      "median.tes": `pub median(input)
  spec
    requires input nonempty
    ensures result ∈ input
    ensures count(input < result) ≤ length(input) ÷ 2
    ensures count(input > result) ≤ length(input) ÷ 2
  ← ?
`,
    },
    args: "spec median.tes",
    exit: null,
  },
  "spec-broken": {
    files: { "podium.tes": SPEC(ORDERED, "times → take 3 → sort") },
    args: "check podium.tes --no-lean",
    keep: /inferred on|refuted|assumed|^Status/,
    exit: 1,
  },
  "effects-refused": {
    files: {
      "report.tes": `use std.fs (readText, writeText)

pub main(path) : String → Unit
  effects
    fs.read
  ← writeText(path, readText(path))
`,
    },
    args: "effects report.tes",
    exit: 1,
  },
  "effects-listed": {
    files: { "load.tes": LOAD },
    args: "effects load.tes",
  },
  against: {
    files: { "edited.tes": "podium(times) ←\n  times → take 3 → sort\n", "podium.tes": PODIUM },
    args: "check edited.tes --against podium.tes --no-lean",
    keep: DIFFERENCE,
    exit: 1,
  },
  "against-ties": {
    files: {
      "edited.tes": `solve(xs) ←
  ranked ← frequencies xs → keysByCount(desc)
  ⟨ most:  ranked → take 3 → product
    least: ranked → reverse → take 3 → product ⟩
`,
      "day1.tes": DAY1,
    },
    args: "check edited.tes --against day1.tes --no-lean",
    keep: DIFFERENCE,
    exit: 1,
  },
  evidence: {
    files: { "podium.tes": SPEC(ORDERED, "times → sort → take 3") },
    args: "check podium.tes",
    keep: /assumed|inferred on|Rust execution|^Status/,
    lean: true,
  },
  certify: {
    files: { "podium.tes": SPEC(ORDERED, "?") },
    args: "synth podium.tes --certify",
    keep: /^Generated|^f\(|bounded smallest|certified optimized/,
    lean: true,
  },
  "certify-plan": {
    files: { "podium.tes": PODIUM },
    show: null,
    args: "certify podium.tes",
    keep: /graph equivalence|strict failure|^Axioms/,
    lean: true,
  },

  // Writing and speeding up programs
  synth: {
    files: { "podium.tes": SPEC(ORDERED, "?") },
    args: "synth podium.tes --no-lean",
    keep: /^Complete|^Guided|^Generated|^f\(|^All promises/,
  },
  plan: { files: { "podium.tes": PODIUM }, args: "plan podium.tes --explain", keep: /^%|Work:|Removed:|Rejected/ },
  "plan-spread": { files: { "spread.tes": "spread(xs) ← ∑i,j (xs[i] - xs[j])²\n" }, args: "plan spread.tes" },

  // State machines
  "invariant-broken": {
    files: { "order.tes": ORDER },
    show: null,
    args: `machine check order.tes --step step --invariant neverTwice ${MACHINE}`,
    pick: invariant,
    exit: null,
  },
  "invariant-holds": {
    files: { "order.tes": ORDER },
    show: null,
    args: `machine check order.tes --step stepFixed --invariant neverTwice ${MACHINE}`,
    pick: invariant,
    exit: null,
  },

  // Arrays
  matmul: {
    files: { "multiply.tes": "multiply(a, b) : Matrix Int m k × Matrix Int k n → Matrix Int m n ← a @ b\n" },
    args: "inspect multiply.tes --dims m=2,k=2,n=2",
    stdin: "1 2 3 4 5 6 7 8",
  },
  einsum: {
    files: { "scores.tes": "scores(query, key) : Array F64 [b,q,d] × Array F64 [b,k,d] → Array F64 [b,q,k] ←\n  einsum[bqd,bkd→bqk](query, key)\n" },
    args: "type scores.tes",
  },
  gradient: {
    files: {
      "fit.tes": `fit(x,w,y) : Matrix F64 n d × Vec F64 d × Vec F64 n → ⟨loss: F64 ∥ next: Vec F64 d⟩ ←
  error ← einsum[ij,j→i](x,w) - y
  loss ← sum (error²)
  ⟨ loss: loss
    next: w - 0.05 × grad(loss,w) ⟩
`,
    },
    args: "inspect fit.tes --dims n=2,d=2",
    stdin: "1 0 0 1 0 0 1 2",
  },

  // Agents
  serve: {
    files: { "podium.tes": PODIUM },
    show: null,
    args: "serve",
    stdin: CALLS.map(([method, params], i) => frame(method, params, i + 1)).join(""),
    pick: replies,
    live: false,
  },
  effects: { files: { "load.tes": LOAD, "notes.txt": "hello" }, show: "load.tes", args: "run load.tes -", stdin: '["notes.txt"]', exit: 1, live: false },
  "effects-granted": {
    files: { "load.tes": LOAD, "notes.txt": "hello" },
    show: null,
    args: "run load.tes - --fs-root=. --read=notes.txt",
    live: false,
    stdin: '["notes.txt"]',
  },

  // Types, tasks and tests
  variants: { files: { "order.tes": VARIANTS('_ → Err("unexpected event")') }, args: "run order.tes" },
  "variants-missing": { files: { "order.tes": VARIANTS('(Shipped(_), _) → Err("closed")') }, args: "run order.tes", exit: 1 },
  opaque: {
    files: {
      "intake.tes": `use patient (ssn, lastFour)

main(name: String, digits: String) → Result ⟨log: String ∥ label: String⟩ String ←
  number ← ssn(digits)?
  patient ← ⟨name: name ∥ ssn: number⟩
  Ok(⟨log: f"Added {patient}" ∥ label: f"SSN ending {lastFour(number)}"⟩)
`,
      "patient.tes": PATIENT,
    },
    show: ["patient.tes", "intake.tes"],
    args: "run intake.tes -",
    stdin: '["Ana", "123456789"]',
  },
  "opaque-forged": {
    files: {
      "export.tes": `use patient (Ssn, Private)

pub exportRow(name: String, number: Ssn) → String ←
  match number
    Private(digits) → f"{name},{digits}"
`,
      "patient.tes": PATIENT,
    },
    args: "check export.tes --no-lean",
    exit: 1,
  },
  tasks: {
    files: {
      "tasks.tes": `use std.task as task

double(x) : Int → Int ← x * 2

main(items) : Seq Int → (String, Seq Int) ←
  task.both(unit ↦ "doubled", unit ↦ task.mapConcurrent(2, double, items, []), [])
`,
    },
    args: "run tasks.tes",
    stdin: "[[1, 2, 3]]",
  },
  cancel: {
    files: {
      "orders.tes": `use std.task as task
use std.time as clock
use std.io (printOrFail as print)

ship(order: String) → Int ←
  _ ← print(f"{order}: reserve stock")
  _ ← print(f"{order}: charge card")
  _ ← clock.sleep(clock.milliseconds(50))
  _ ← print(f"{order}: send email")
  0

perBox(items: Int, boxes: Int) → Int ←
  _ ← clock.sleep(clock.milliseconds(10))
  quotient(items, boxes)

main(boxes: Int) → (Int, Int) ←
  task.both(_ ↦ ship("Order 7"), _ ↦ perBox(12, boxes), ["io.stdout", "time.timer"])
`,
    },
    args: "run orders.tes --stdout --timer",
    stdin: "0",
    exit: 1,
  },
  tests: {
    files: {
      "average.tes": `average(xs)
  spec
    requires length xs ≥ 1
  ← sum xs ÷ length xs

test average
  "singleton": [4] ⇒ 4
  "pair": [1,2] ⇒ 1.5

property "a sorted prefix is never longer than the input"
  for xs : Vec Int n, k : Int
    requires 0 ≤ k ≤ n
    assert length(sort(xs)) = n
    assert k ≤ length(sort(xs))
`,
    },
    args: "test average.tes",
  },
  notes: noted(),
  "notes-length": noted("length ≥ 3"),
  "notes-distinct": noted("distinct-count ≥ 3"),
  "notes-both": noted("length ≥ 3", "distinct-count ≥ 3"),
  "notes-effects": { files: { "report.tes": NOTES }, args: "effects report.tes" },
  mutate: {
    files: {
      "postage.tes": `pub postage(grams: Int) → Int ←
  if grams > 100 then 250 else 120

test "a letter"
  assert postage(20) = 120

test "a parcel"
  assert postage(500) = 250
`,
    },
    args: "test --mutate postage.tes",
    exit: 1,
  },

  // Failures, waits and restarts
  sim: {
    files: {
      "config.tes": `use std.fs (tryWriteText)

main(path, text) : String × String → Result Unit IOError ← tryWriteText(path, text)

sim "failed write preserves the prior contents"
  seed 42
  setup
    sim.model("text-files/1")
    sim.writeFile("config", "prior")
    sim.grantWrite("config")
  fault
    next writeText("config") fails Unavailable
  run
    outcome ← main("config", "replacement")
  expect
    after writeText("config") sim.file("config") = "prior"
    outcome = Err(Unavailable)
`,
    },
    args: "sim config.tes",
  },
  durable: {
    files: {
      "order.tes": `use std.time (sleep, nanoseconds)

main(request) : Int → Int ←
  retained ← ⟨order: request + 1 ∥ active: true⟩
  waitForStock ← sleep(nanoseconds(5))
  total ← retained.order + (if retained.active then 2 else 0)
  waitForShipment ← sleep(nanoseconds(10))
  total + request
`,
    },
    args: "durable order.tes fulfillment 1",
    pick: saved,
  },
  "durable-refused": {
    files: {
      "socket.tes": `use std.net (connect, close)
use std.time (sleep, nanoseconds)

main(endpoint) : String → Result Unit IOError ←
  socket ← connect(endpoint)?
  wait ← sleep(nanoseconds(5))
  close(socket)
`,
    },
    args: "durable socket.tes fulfillment 1",
    exit: 1,
  },
};
