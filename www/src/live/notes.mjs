// Turns `tessera check --find-failure` and `tessera effects` into notes beside
// the lines they are about. Used at build time for recorded output and in the
// browser for live output. Anything it has no plainer words for is shown as
// the compiler wrote it.
import { escape, highlight } from "./highlight.mjs";

const CONDITIONS = [
  [/^Sum of .* must stay within 64 bits in an executable$/, () => "a total too big for 64 bits, in an executable"],
  [/^length\(%\d+\) > 0 \(division by length\)$/, () => "an empty list, which would divide by zero"],
  [/^length\(%\d+\) ≥ (\d+) \(elements\)$/, (n) => `fewer than ${n} values`],
  [/^length\(%\d+\) ≥ (\d+) \(distinct keys\)$/, (n) => `fewer than ${n} different values`],
];
const PROMISES = [
  [/^length = (\d+)$/, (n) => `exactly ${n} ${n === "1" ? "value" : "values"}`],
  [/^smallest values of input$/, () => "the smallest in the input"],
  [/^largest values of input$/, () => "the largest in the input"],
  [/^nondecreasing$/, () => "in increasing order"],
  [/^nonincreasing$/, () => "in decreasing order"],
  [/^distinct$/, () => "no repeats"],
  [/^submultiset of input$/, () => "all from the input"],
];
const REWRITES = [
  [/^bounded smallest k=(\d+)/, (n) => `keeps the best ${n} as it goes instead of sorting everything`],
  [/^bounded largest k=(\d+)/, (n) => `keeps the best ${n} as it goes instead of sorting everything`],
  [/^stable (?:desc|asc) k=(\d+)/, (n) => `keeps the best ${n} as it goes instead of ranking everything`],
];

const say = (table, text) => {
  for (const [pattern, words] of table) {
    const match = text.match(pattern);
    if (match) return words(...match.slice(1));
  }
  // The compiler states what must hold, and these notes say what can go wrong.
  return (table === CONDITIONS ? "unless " : "") + text.replace(/%(\d+)/g, "step $1");
};
/** Its place in the table, so that the notes always read in the same order. */
const rank = (table, text) => table.findIndex(([pattern]) => pattern.test(text)) >>> 0;

/** The indented lines under a heading. */
const under = (text, heading) => {
  const lines = text.split("\n");
  const at = lines.indexOf(heading);
  if (at < 0) return [];
  const end = lines.findIndex((line, i) => i > at && !line.startsWith("  "));
  return lines.slice(at + 1, end < 0 ? undefined : end).map((line) => line.trim());
};

/** Returns what the compiler said, by line, or null if it didn't get that far. */
export function parseNotes(source, check, effects = "") {
  if (!/^Types: /m.test(check)) return null;
  const lines = source.trimEnd().split("\n");
  const notes = [];
  const rest = [];
  const add = (line, kind, text) => (line ? notes.push({ line, kind, text }) : rest.push({ kind, text }));

  for (const item of under(check, "Remaining runtime conditions:")) {
    const [, line, text] = item.match(/^line (\d+), %\d+: (.*)$/) ?? [];
    if (line) add(+line, "fails", say(CONDITIONS, text));
    else rest.push({ kind: "fails", text: say(CONDITIONS, item) });
  }
  for (const item of under(check, "Inferred on success:")) {
    const [, field, list] = item.match(/^(\S+): (.*)$/) ?? [];
    if (!field) continue;
    const words = list.split(", ").filter((word, _, all) => word !== "nonempty" || !all.some((other) => /^length = [1-9]/.test(other)));
    const line = lines.findIndex((text) => text.replace(/#.*/, "").match(/^\s*(?:⟨\s*)?([\p{L}_][\p{L}\p{N}_]*)\s*:/u)?.[1] === field) + 1;
    const only = field === "result" ? lines.length : 0;
    add(line || only, "result", words.sort((a, b) => rank(PROMISES, a) - rank(PROMISES, b)).map((word) => say(PROMISES, word)).join(", "));
  }
  // The report names a rewrite by step, not by line. Each one ends in a take,
  // and steps are numbered in source order, so they pair up when the counts do.
  const rewrites = [...check.matchAll(/^%\d+ → %\d+: (.*)$/gm)].map((match) => match[1]);
  const takes = lines.flatMap((text, i) => [...text.replace(/#.*/, "").matchAll(/\btake\b|↑\s*\d/g)].map(() => i + 1));
  for (const [i, text] of rewrites.entries()) add(rewrites.length === takes.length ? takes[i] : 0, "sped", say(REWRITES, text));

  const [, input, where] = check.match(/^Failure witness: (.*)\n {2}(.*)$/m) ?? [];
  const [, line, why] = where?.match(/^line (\d+): (.*)$/) ?? [];
  const witness = input && { input, line: line && +line, why: (why ?? where).replace(/^\S+ (?:%\d+ ?)+: /, "").replace(/ at index \d+/, "").replace(/ \(from %\d+\)$/, "") };
  const tried = check.match(/^No failure in (\d+) test inputs/m)?.[1];
  return { lines, notes, rest, witness, tried, reaches: effects.match(/^ {2}Inferred effects: \{(.*)\}$/m)?.[1] };
}

const LABELS = { fails: "can fail", gone: "ruled out", result: "result", sped: "faster" };

/** One row per line, with its notes. `before` is the same program without its
    fixes, to show what they ruled out. */
export function notesHtml(report, before) {
  const { lines, notes, rest, witness, tried, reaches } = report;
  const gone = (before?.notes ?? [])
    .filter((note) => note.kind === "fails")
    .map((note) => ({ kind: "gone", text: note.text, line: lines.findIndex((line) => line.trim() === before.lines[note.line - 1].trim()) + 1 }))
    .filter((note) => note.line && !notes.some((other) => other.kind === "fails" && other.line === note.line && other.text === note.text));
  const draw = ({ kind, text }) => `<li class="note is-${kind}"><b>${LABELS[kind]}</b> ${escape(text)}</li>`;
  const rows = lines.map((text, i) => {
    const mine = [...notes, ...gone].filter((note) => note.line === i + 1);
    const order = ["fails", "gone", "result", "sped"];
    mine.sort((a, b) => order.indexOf(a.kind) - order.indexOf(b.kind));
    const breaks = witness?.line === i + 1;
    return `<div class="notes-row${breaks ? " is-breaking" : ""}"><code style="--in:${text.search(/\S|$/) + 2}ch">${highlight(text) || " "}</code>${mine.length ? `<ul>${mine.map(draw).join("")}</ul>` : ""}</div>`;
  });
  const about = [];
  if (witness) about.push(`<p class="notes-witness"><b>Breaks for</b> <code>${escape(witness.input)}</code>: ${escape(witness.why)}${witness.line ? `, line ${witness.line}` : ""}</p>`);
  else if (tried) about.push(`<p>No failure in ${(+tried).toLocaleString("en-US")} small inputs tried.</p>`);
  if (reaches !== undefined) about.push(`<p><b>Touches</b> ${reaches ? `<code>${escape(reaches)}</code>` : "nothing outside the program: no files, network or clock"}</p>`);
  return `<div class="notes-code">${rows.join("")}</div>${rest.length ? `<ul class="notes-rest">${rest.map(draw).join("")}</ul>` : ""}<div class="notes-about">${about.join("")}</div>`;
}
