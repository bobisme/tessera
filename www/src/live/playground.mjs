import { DAY1, NOTES as TIMES, REPORT, examples } from "../examples/examples.mjs";
import { highlight } from "./highlight.mjs";
import { notesHtml, parseNotes } from "./notes.mjs";
import { busy, el, press, supported, tessera, textOf, timeText } from "./runtime.mjs";
import { linkTrace, parseTrace, traceHtml } from "./trace.mjs";

/* ---------- Programs to start from ---------- */

const TRACE = { label: "Trace", args: ["inspect", "program.tes"], input: true };
const RUN = { label: "Run", args: ["run", "program.tes"], input: true };
const PLAN = { label: "Plan", args: ["plan", "program.tes"] };
const NOTES = { label: "Notes", args: ["check", "program.tes", "--find-failure", "--no-lean"] };
const BREAK = { label: "Find a failure", args: ["check", "program.tes", "--find-failure", "--no-lean"] };

const PRESETS = {
  report: {
    commands: [TRACE, RUN, PLAN],
    input: "5 -2 9 1 7",
    note: "Point at a number to see everywhere it goes. Then try Plan: the pair sum becomes three running totals, and the top three never sorts the whole list.",
    source: REPORT,
  },
  notes: {
    commands: [NOTES, TRACE, RUN, PLAN],
    input: "61 58 64 58 60",
    note: "Everything the compiler knows, beside the line it's about. Change the program and the notes change with it.",
    source: TIMES,
  },
  glyph: {
    commands: [TRACE, RUN, PLAN],
    input: examples.glyphs.stdin,
    note: "A whole program in symbols. In the counts, ×2 means seen twice. Both rankings break ties by which number came first.",
    source: examples.glyphs.files["day1.tes"],
  },
  shortcut: {
    commands: [{ label: "Compare", args: ["check", "program.tes", "--against", "original.tes", "--no-lean"] }, TRACE, PLAN],
    input: "2 3 5 7",
    files: { "original.tes": DAY1 },
    note: "A tempting cleanup: rank once, and reverse it to get the least frequent. Reversing also reverses the ties, and Tessera finds a four-number input that shows it.",
    source: `# The original ranks twice, with keysByCount(desc) and keysByCount(asc).\n${examples["against-ties"].files["edited.tes"]}`,
  },
  hole: {
    commands: [
      { label: "Fill the hole", args: ["synth", "program.tes", "--no-lean", "--source"] },
      { label: "Check the spec", args: ["spec", "program.tes"] },
    ],
    note: "There is no code here, only promises. Tessera writes the last line. Delete a promise and check whether the rest still allow only one answer.",
    source: examples.synth.files["podium.tes"],
  },
  fail: {
    commands: [BREAK, RUN, TRACE],
    input: "3037000500 3037000500 2",
    note: "Tessera searches for an input that makes this program fail. Integers never wrap around silently: an overflow stops the run and names the line.",
    source: examples["find-failure"].files["summary.tes"],
  },
};

/* ---------- The editor ---------- */

function drawText(text, failed) {
  const root = el("div");
  const found = text.match(/^(?:Counterexample|Failure witness):.*(?:\n {2}.*)*/m);
  if (found) {
    root.append(el("pre", "out is-found", found[0]));
    const all = el("details");
    all.append(el("summary", "", "Full report"), el("pre", "out", text));
    root.append(all);
  } else root.append(el("pre", failed ? "out is-failed" : "out", text));
  return root;
}

export function playground(root) {
  if (!supported()) return;
  // The recorded example is only for pages without a working compiler.
  root.querySelector("[data-static]").remove();
  const find = (name) => root.querySelector(`[data-${name}]`);
  const presets = find("presets");
  const source = root.querySelector("textarea");
  const paint = find("paint");
  const inputRow = find("input");
  const input = inputRow.querySelector("input");
  const commands = find("commands");
  const status = find("status");
  const output = find("output");
  const note = find("note");
  let preset;
  let command;
  let turn = 0;
  let timer;

  const repaint = () => {
    // The trailing space keeps the last empty line as tall as the textarea's.
    paint.innerHTML = `${highlight(source.value)} `;
  };

  async function run() {
    clearTimeout(timer);
    const mine = ++turn;
    status.textContent = busy();
    try {
      const result = await tessera(command.args, { ...preset.files, "program.tes": source.value }, command.input ? input.value : "");
      if (mine !== turn) return;
      const text = textOf(result);
      if (command === NOTES) {
        const effects = await tessera(["effects", "program.tes"], { "program.tes": source.value });
        if (mine !== turn) return;
        const report = parseNotes(source.value, text, effects.stdout);
        if (report) {
          const drawn = el("div", "notes");
          drawn.innerHTML = notesHtml(report);
          output.replaceChildren(drawn);
        } else {
          // Not a mistake in the program: check has no notes for its kind yet.
          const uncovered = /unsupported for composite graphs|requires an explicit host provider|indexed operations require/.test(text);
          if (uncovered) output.replaceChildren(el("p", "playground-note", "There are no notes for this kind of program yet. They cover calculations over one list of whole numbers."));
          else output.replaceChildren(drawText(text, result.code !== 0));
        }
        status.textContent = `tessera check and effects · ${timeText(result.ms + effects.ms)} in your browser`;
        return;
      }
      const trace = command === TRACE && result.code === 0 && parseTrace(text);
      if (trace) {
        const drawn = el("div", "trace");
        drawn.innerHTML = traceHtml(trace);
        linkTrace(drawn);
        output.replaceChildren(drawn);
      } else output.replaceChildren(drawText(text, result.code !== 0));
      status.textContent = `tessera ${command.args.join(" ")}${command.input ? " < input" : ""} · ${timeText(result.ms)} in your browser`;
    } catch (error) {
      if (mine !== turn) return;
      status.textContent = error.message;
      output.replaceChildren();
    }
  }

  function choose(next) {
    command = next;
    press(commands, (node) => node.runs === next);
    inputRow.hidden = !next.input;
  }

  function open(name, start = true) {
    preset = PRESETS[name];
    press(presets, (node) => node.dataset.preset === name);
    source.value = preset.source;
    source.rows = Math.max(5, preset.source.trimEnd().split("\n").length + 1);
    input.value = preset.input ?? "";
    note.textContent = preset.note;
    repaint();
    commands.replaceChildren(
      ...preset.commands.map((item) => {
        const node = el("button", "", item.label);
        node.type = "button";
        node.runs = item;
        node.addEventListener("click", () => {
          choose(item);
          run();
        });
        return node;
      }),
    );
    choose(preset.commands[0]);
    if (start) run();
  }

  presets.addEventListener("click", (event) => {
    const name = event.target.closest("button")?.dataset.preset;
    if (name) open(name);
  });
  const edited = () => {
    clearTimeout(timer);
    timer = setTimeout(run, 350);
  };
  source.addEventListener("input", () => {
    repaint();
    edited();
  });
  source.addEventListener("scroll", () => {
    paint.scrollLeft = source.scrollLeft;
    paint.scrollTop = source.scrollTop;
  });
  input.addEventListener("input", edited);

  // The page already shows the first program's recorded trace, so there is
  // something to explore before the compiler has been downloaded.
  const linked = root.closest("[data-linkable]") && location.hash.slice(1);
  if (Object.hasOwn(PRESETS, linked)) open(linked);
  else {
    open("report", false);
    linkTrace(output.querySelector(".trace"));
    status.textContent = "Recorded output. Edit anything and it runs here.";
  }
  for (const node of root.querySelectorAll("[hidden][data-live]")) node.hidden = false;
}
